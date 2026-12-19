//! Native iOS 261002 login flow: ZDK device minting, precheck, password login, OTP, doLogin hydration, and getKeySet refresh.

use std::{
    collections::BTreeMap,
    fmt,
    path::Path,
    time::Duration,
};

use axum::http::StatusCode;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::mobile::{
    constants::*,
    crypto::{
        DEFAULT_MAX_DECOMPRESS_BYTES, decrypt_zcid_params, decrypt_zcid_prefix_cbc_or_ecb,
        encrypt_phone_bound_value, encrypt_zcid_params, extract_zcid_identity, gunzip_or_inflate,
        is_hex, make_signature,
    },
    session::{
        MobileDeviceIdentity, MobileSession, SocketServerEntry, normalize_friend_host,
        sanitize_service_host_lists, sanitize_service_hosts,
    },
};

const FORM_SAFE: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_');
const CHALLENGE_TTL_MS: i64 = 600_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MobileError {
    InvalidArgument(String),
    Crypto(String),
    Transport(String),
    Storage(String),
    SafetyGate(String),
    Timeout(String),
    SessionExpired { code: i32, message: String },
    Server { code: i32, message: String },
}

impl MobileError {
    pub fn code(&self) -> Option<i32> {
        match self {
            Self::SessionExpired { code, .. } | Self::Server { code, .. } => Some(*code),
            _ => None,
        }
    }

    pub fn status_code(&self) -> StatusCode {
        match self {
            Self::InvalidArgument(_) => StatusCode::BAD_REQUEST,
            Self::SessionExpired { .. } => StatusCode::UNAUTHORIZED,
            Self::SafetyGate(_) => StatusCode::FORBIDDEN,
            Self::Timeout(_) => StatusCode::GATEWAY_TIMEOUT,
            Self::Transport(_) => StatusCode::BAD_GATEWAY,
            Self::Server { code, .. }
                if *code == ERR_SESSION_EXPIRED
                    || *code == ERR_FEMC_INVALID_SESSION
                    || *code == ERR_INVALID_SESSION_KEY =>
            {
                StatusCode::UNAUTHORIZED
            }
            Self::Server { .. } => StatusCode::BAD_GATEWAY,
            Self::Crypto(_) | Self::Storage(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    pub fn is_terminal_auth_error(&self) -> bool {
        match self {
            Self::SessionExpired { .. } | Self::SafetyGate(_) => true,
            Self::Server { code, .. } => {
                *code == ERR_SESSION_EXPIRED || *code == ERR_FEMC_INVALID_SESSION || *code == -1
            }
            _ => false,
        }
    }
}

impl fmt::Display for MobileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidArgument(m)
            | Self::Crypto(m)
            | Self::Transport(m)
            | Self::Storage(m)
            | Self::SafetyGate(m)
            | Self::Timeout(m) => f.write_str(m),
            Self::SessionExpired { code, message } => write!(f, "session expired ({code}): {message}"),
            Self::Server { code, message } => write!(f, "server error ({code}): {message}"),
        }
    }
}

impl std::error::Error for MobileError {}

pub fn normalize_vn_phone(raw: &str) -> Result<String, MobileError> {
    let compact: String = raw
        .trim()
        .chars()
        .filter(|c| !matches!(c, ' ' | '(' | ')' | '-'))
        .collect();
    let nat = if let Some(rest) = compact.strip_prefix("+84") {
        rest
    } else if let Some(rest) = compact.strip_prefix("84") {
        rest
    } else if let Some(rest) = compact.strip_prefix('0') {
        rest
    } else {
        compact.as_str()
    };
    if nat.len() == 9 && nat.bytes().all(|b| b.is_ascii_digit()) {
        Ok(format!("+84{nat}"))
    } else {
        Err(MobileError::InvalidArgument(
            "Cần số di động VN hợp lệ (09.., 84.., +84..)".into(),
        ))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PendingLoginChallenge {
    pub phone: String,
    pub fields: Vec<String>,
    pub session_token: Option<String>,
    pub verification_token: Option<String>,
    pub pwd_token: Option<String>,
    pub activation_token: Option<String>,
    pub activation_type: Option<i32>,
    pub method: Option<String>,
    pub is_forgot_password: bool,
    pub error_code: Option<i32>,
    pub error_message: Option<String>,
    pub otp_length: i32,
    pub sms_gateway: Option<String>,
    pub sms_content_hint: Option<String>,
    pub sms_format: Option<String>,
    pub timeout_seconds: Option<i32>,
    pub title: Option<String>,
    pub created_at_ms: i64,
    /// Phiên xác minh thiết bị (tham số `session` trong secure_url khi Zalo trả mã 2048).
    /// Dùng cùng secure_origin để gọi đúng máy chủ do Zalo trả về.
    #[serde(default)]
    pub secure_session: Option<String>,
    /// Origin lấy từ secure_url; phiên cũ thiếu trường này phải đăng nhập lại.
    #[serde(default)]
    pub secure_origin: Option<String>,
    /// Query nguyên bản (không tái mã hoá session).
    #[serde(default)]
    pub secure_query: Option<String>,
    #[serde(default)]
    pub verify_qr_token: Option<String>,
    #[serde(default)]
    pub verified_token: Option<String>,
    #[serde(default)]
    pub seq_question_type: Option<String>,
    #[serde(default)]
    pub seq_choices: Vec<String>,
}

impl PendingLoginChallenge {
    pub(crate) fn new_secure(
        phone: String,
        secure_url: &str,
        pwd_token: Option<String>,
        now_ms: i64,
    ) -> Self {
        Self {
            phone,
            fields: Vec::new(),
            session_token: None,
            verification_token: None,
            pwd_token,
            activation_token: None,
            activation_type: None,
            method: None,
            is_forgot_password: false,
            error_code: Some(2048),
            error_message: None,
            otp_length: 6,
            sms_gateway: None,
            sms_content_hint: None,
            sms_format: None,
            timeout_seconds: None,
            title: None,
            created_at_ms: now_ms,
            secure_session: extract_url_query(secure_url, "session"),
            secure_origin: verification_origin(secure_url).ok(),
            secure_query: reqwest::Url::parse(secure_url).ok().and_then(|u| u.query().map(str::to_owned)),
            verify_qr_token: None,
            verified_token: None,
            seq_question_type: None,
            seq_choices: Vec::new(),
        }
    }

    pub fn is_expired(&self, now_ms: i64) -> bool {
        now_ms.saturating_sub(self.created_at_ms) > CHALLENGE_TTL_MS
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct OtpChallengeInfo {
    pub sent: bool,
    pub method: String,
    pub otp_length: i32,
    pub sms_gateway: Option<String>,
    pub sms_content_hint: Option<String>,
    pub sms_format: Option<String>,
    pub timeout_seconds: Option<i32>,
    pub title: Option<String>,
    pub delivery_message: String,
    pub error_code: Option<i32>,
    pub error_message: Option<String>,
    pub secure_url: Option<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum LoginOutcome {
    Authenticated {
        session: MobileSession,
    },
    OtpRequired {
        fields: Vec<String>,
        error_code: Option<i32>,
        error_message: Option<String>,
        otp_length: i32,
        sms_gateway: Option<String>,
        sms_content_hint: Option<String>,
    },
    SecureVerification {
        secure_url: String,
        error_code: i32,
    },
    /// Zalo đòi Captcha kéo trượt (2060). Đường dẫn + mã phiên giữ ở máy chủ (không gửi ra trình duyệt);
    /// WebUI mở `/api/mobile/captcha/view` (Ralo làm proxy) rồi đăng nhập lại kèm `captcha_token`.
    CaptchaRequired {
        error_code: i32,
        #[serde(skip_serializing)]
        captcha: CaptchaChallenge,
    },
    Rejected {
        error_code: Option<i32>,
        error_message: String,
    },
}

/// Nhãn ngắn của kết quả đăng nhập để ghi log chẩn đoán. KHÔNG chứa token, khoá hay mã OTP.
fn login_outcome_tag(o: &LoginOutcome) -> String {
    match o {
        LoginOutcome::Authenticated { .. } => "Authenticated".to_string(),
        LoginOutcome::OtpRequired { error_code, .. } => format!("OtpRequired ec={error_code:?}"),
        LoginOutcome::SecureVerification { error_code, .. } => {
            format!("SecureVerification ec={error_code}")
        }
        LoginOutcome::CaptchaRequired { error_code, .. } => format!("CaptchaRequired ec={error_code}"),
        LoginOutcome::Rejected { error_code, error_message } => {
            format!("Rejected ec={error_code:?} msg={error_message}")
        }
    }
}

/// Captcha kéo trượt Zalo (mã 2060): trang `secureUrl` (zmcaptcha) + `sessionToken`. App nạp trang trong webview với cookie
/// `<host>_zlink3rd` = url, `<host>_zacc_session` = sessionToken (LoginSecurityQuestionWebView + q1f, APK 26.11.02).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptchaChallenge {
    pub url: String,
    pub session_token: String,
}

#[derive(Clone, Debug)]
pub struct PrecheckResult {
    pub http_status: u16,
    pub session_token: Option<String>,
    pub device_identifier: Option<String>,
    pub error_code: Option<i32>,
    pub error_message: Option<String>,
    pub raw_error_message: Option<String>,
    pub secure_url: Option<String>,
    pub pwd_token: Option<String>,
    pub captcha: Option<CaptchaChallenge>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct VerifyQrData {
    #[serde(skip_serializing)]
    pub token: String,
    pub qr_image: String,
    pub remain_secs: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VerifyQrStatus {
    Waiting,
    Scanned {
        verify_token: String,
        ten_ban: Option<String>,
    },
    Rejected {
        ten_ban: Option<String>,
        error_message: Option<String>,
    },
    Expired {
        error_message: Option<String>,
    },
}

pub const QR_LOGIN_MAX_LEN: usize = 4096;
pub const QR_TOKEN_MAX_LEN: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QrLoginDeviceInfo {
    pub ten: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub loai: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vi_tri: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub companion_id: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecodedQrLogin {
    pub qr_token: String,
    pub thiet_bi: QrLoginDeviceInfo,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verify_relink: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QrLoginConfirmResult {
    pub ok: bool,
    pub dong_y: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QrLoginError {
    InvalidArgument(&'static str),
    Unsupported(&'static str),
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct VerifyQuestionChoice {
    pub value: String,
    pub title: String,
    pub thumb: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VerifyQuestionResult {
    AlreadyVerified {
        access_token: String,
    },
    Question {
        question_type: String,
        choices: Vec<VerifyQuestionChoice>,
    },
    Exhausted {
        error_code: i64,
        error_message: String,
        enabled_qr: bool,
    },
    Error {
        error_code: i64,
        error_message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VerifyAnswerResult {
    Verified {
        access_token: String,
    },
    WrongAnswer {
        error_code: i64,
        error_message: String,
    },
    Exhausted {
        error_code: i64,
        error_message: String,
        enabled_qr: bool,
    },
    SessionInvalid {
        error_code: i64,
        error_message: String,
    },
    Error {
        error_code: i64,
        error_message: String,
    },
}

#[derive(Clone)]
pub struct MobileLoginClient {
    register_host: String,
    zdk_base_url: String,
    api_key: String,
    api_secret: String,
    password_key_prefix: String,
    verify_host: Option<String>,
    http: reqwest::Client,
}

impl MobileLoginClient {
    pub fn new(proxy_path: Option<&Path>) -> Result<Self, MobileError> {
        Self::with_hosts(DEFAULT_REGISTER_HOST, ZDK_BASE_URL, proxy_path)
    }

    pub fn with_hosts(
        register_host: impl Into<String>,
        zdk_base_url: impl Into<String>,
        proxy_path: Option<&Path>,
    ) -> Result<Self, MobileError> {
        let http = build_http_client(proxy_path)?;
        Ok(Self {
            register_host: register_host.into().trim_end_matches('/').to_owned(),
            zdk_base_url: zdk_base_url.into().trim_end_matches('/').to_owned(),
            api_key: DEFAULT_API_KEY.to_owned(),
            api_secret: DEFAULT_API_SECRET.to_owned(),
            password_key_prefix: PASSWORD_KEY_PREFIX.to_owned(),
            verify_host: None,
            http,
        })
    }

    /// Chỉ test được phép dùng HTTP tới máy chủ giả.
    #[cfg(test)]
    pub(crate) fn with_verify_host(mut self, host: impl Into<String>) -> Self {
        self.verify_host = Some(host.into().trim_end_matches('/').to_owned());
        self
    }

    pub(crate) fn http_client(&self) -> &reqwest::Client {
        &self.http
    }

    fn resolved_register_candidates(&self, session: &MobileSession) -> Vec<String> {
        let register_keys = ["register_talk_m_s", "register_talk_m", "register"];
        let has_loopback_service = register_keys.iter().any(|k| {
            session
                .service_hosts
                .get(*k)
                .is_some_and(|u| crate::mobile::service_map::is_loopback_http_url(u))
                || session.service_host_lists.get(*k).is_some_and(|list| {
                    list.iter()
                        .any(|u| crate::mobile::service_map::is_loopback_http_url(u))
                })
        });
        let defaults: Vec<&str> = if has_loopback_service
            && !crate::mobile::service_map::is_loopback_http_url(&self.register_host)
        {
            Vec::new()
        } else {
            vec![&self.register_host]
        };
        session.resolved_service_hosts(&register_keys, &defaults)
    }

    pub(crate) fn for_challenge(&self, challenge: &PendingLoginChallenge) -> Result<Self, MobileError> {
        // Giữ override HTTP trong các test cũ; production luôn lấy origin từ challenge.
        #[cfg(test)]
        if self.verify_host.is_some() { return Ok(self.clone()); }
        let origin = challenge.secure_origin.as_deref().ok_or_else(||
            MobileError::InvalidArgument("Thiếu host xác minh từ secure_url; hãy đăng nhập lại".into()))?;
        let mut client = self.clone();
        client.verify_host = Some(verification_origin(origin)?);
        Ok(client)
    }

    pub async fn ensure_device_identifier(
        &self,
        identity: &mut MobileDeviceIdentity,
    ) -> Result<String, MobileError> {
        let now_ms = (crate::auth::now() * 1000.0) as i64;
        let mut expired_sid = String::new();

        if let Some(dev_id) = identity.device_identifier.as_deref().map(str::trim) {
            if !dev_id.is_empty() {
                let expired = identity
                    .device_identifier_expires_at_ms
                    .is_some_and(|exp| exp > 0 && exp <= now_ms + 60_000);
                if !expired {
                    return Ok(dev_id.to_owned());
                }
                expired_sid = dev_id.to_owned();
                identity.device_identifier = None;
                identity.device_identifier_expires_at_ms = None;
            }
        }

        let hw_model = {
            let trimmed = identity.hardware_model.trim();
            if trimmed.is_empty() {
                "iPhone17,1".to_owned()
            } else {
                trimmed.to_owned()
            }
        };
        let osv = identity.os_version();
        let screen_size = format!("{}x{}", identity.width, identity.height);
        let device_json = serde_json::to_string(&json!({
            "dId": identity.vendor_id,
            "mod": &hw_model,
        }))
        .map_err(|e| MobileError::Crypto(format!("json encode device failed: {e}")))?;
        let ua = user_agent_for_platform(&identity.short_model(), &osv);

        let had_cached_sdk = identity
            .zdk_sdk_id
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        let mut sdk_id = identity
            .zdk_sdk_id
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_owned();

        if sdk_id.is_empty() {
            sdk_id = self
                .register_zdk_sdk(&hw_model, &osv, &screen_size, &device_json, &ua)
                .await;
            if !sdk_id.is_empty() {
                identity.zdk_sdk_id = Some(sdk_id.clone());
            }
        }
        if sdk_id.is_empty() {
            return Ok(String::new());
        }

        match self
            .mint_zdk_device_id(
                identity,
                &sdk_id,
                &hw_model,
                &osv,
                &screen_size,
                &device_json,
                &expired_sid,
                &ua,
            )
            .await
        {
            Ok(dev_id) => Ok(dev_id),
            Err(true) if had_cached_sdk => {
                identity.zdk_sdk_id = None;
                let fresh_sdk = self
                    .register_zdk_sdk(&hw_model, &osv, &screen_size, &device_json, &ua)
                    .await;
                if fresh_sdk.is_empty() {
                    return Ok(String::new());
                }
                identity.zdk_sdk_id = Some(fresh_sdk.clone());
                Ok(self
                    .mint_zdk_device_id(
                        identity,
                        &fresh_sdk,
                        &hw_model,
                        &osv,
                        &screen_size,
                        &device_json,
                        &expired_sid,
                        &ua,
                    )
                    .await
                    .unwrap_or_default())
            }
            Err(_) => Ok(String::new()),
        }
    }

    async fn register_zdk_sdk(
        &self,
        hw_model: &str,
        osv: &str,
        screen_size: &str,
        device_json: &str,
        ua: &str,
    ) -> String {
        let url = format!("{}/sdk/mobile/ios", self.zdk_base_url);
        let body = [
            "pl=ios".to_owned(),
            format!("appId={}", form_encode(ZDK_APP_ID)),
            format!("sdkv={}", form_encode(ZDK_SDK_VERSION)),
            format!("osv={}", form_encode(osv)),
            format!("model={}", form_encode(hw_model)),
            format!("screenSize={}", form_encode(screen_size)),
            format!("device={}", form_encode(device_json)),
        ]
        .join("&");

        let Ok(resp) = self
            .http
            .post(&url)
            .header("Content-Type", "application/x-www-form-urlencoded; charset=utf-8")
            .header("Accept", "*/*")
            .header("User-Agent", ua)
            .body(body)
            .send()
            .await
        else {
            return String::new();
        };
        let Ok(bytes) = resp.bytes().await else {
            return String::new();
        };
        let raw = gunzip_or_inflate(&bytes, DEFAULT_MAX_DECOMPRESS_BYTES)
            .unwrap_or_else(|| bytes.to_vec());
        let Ok(obj) = serde_json::from_slice::<Value>(&raw) else {
            return String::new();
        };
        first_non_empty_str(&[
            obj.pointer("/data/sdkId"),
            obj.get("sdkId"),
        ])
        .unwrap_or_default()
    }

    async fn mint_zdk_device_id(
        &self,
        identity: &mut MobileDeviceIdentity,
        sdk_id: &str,
        hw_model: &str,
        osv: &str,
        screen_size: &str,
        device_json: &str,
        existing_sid: &str,
        ua: &str,
    ) -> Result<String, bool> {
        let url = format!("{}/id/mobile/ios", self.zdk_base_url);
        let is_pad = hw_model.to_ascii_lowercase().starts_with("ipad");
        let data_json = serde_json::to_string(&json!({
            "adId": identity.idfa,
            "av": ZDK_APP_VERSION,
            "bId": ZDK_BUNDLE_ID,
            "dId": identity.vendor_id,
            "dIdType": "advertiserId",
            "dev_type": if is_pad { "tablet" } else { "mobile" },
            "dpi": identity.scale,
            "lang": "vi",
            "lat": 0,
            "lng": 0,
            "mnft": "Apple",
            "mod": hw_model,
            "osv": osv,
            "sId": existing_sid,
            "ss": screen_size,
            "tz": "+7",
        }))
        .map_err(|_| false)?;

        let ts_str = ((crate::auth::now() * 1000.0) as i64).to_string();
        let mut sig_params = BTreeMap::new();
        sig_params.insert("pl".into(), "ios".into());
        sig_params.insert("appId".into(), ZDK_APP_ID.into());
        sig_params.insert("device".into(), device_json.into());
        sig_params.insert("data".into(), data_json.clone());
        sig_params.insert("viewer".into(), String::new());
        sig_params.insert("ts".into(), ts_str.clone());
        sig_params.insert("sdkId".into(), sdk_id.into());
        let sig = make_signature(&sig_params, ZDK_SECRET_KEY);

        let body = [
            "pl=ios".to_owned(),
            format!("appId={}", form_encode(ZDK_APP_ID)),
            format!("device={}", form_encode(device_json)),
            format!("data={}", form_encode(&data_json)),
            "viewer=".to_owned(),
            format!("ts={}", form_encode(&ts_str)),
            format!("sig={}", form_encode(&sig)),
            format!("sdkId={}", form_encode(sdk_id)),
        ]
        .join("&");

        let resp = self
            .http
            .post(&url)
            .header("Content-Type", "application/x-www-form-urlencoded; charset=utf-8")
            .header("Accept", "*/*")
            .header("User-Agent", ua)
            .body(body)
            .send()
            .await
            .map_err(|_| false)?;
        let bytes = resp.bytes().await.map_err(|_| false)?;
        let raw = gunzip_or_inflate(&bytes, DEFAULT_MAX_DECOMPRESS_BYTES)
            .unwrap_or_else(|| bytes.to_vec());
        let obj: Value = serde_json::from_slice(&raw).map_err(|_| false)?;
        let Some(dev_id) = first_non_empty_str(&[
            obj.pointer("/data/deviceId"),
            obj.pointer("/data/device_id"),
            obj.get("deviceId"),
        ]) else {
            return Err(true);
        };
        let raw_exp = json_i64(
            obj.pointer("/data/expire")
                .or_else(|| obj.pointer("/data/expires"))
                .or_else(|| obj.get("expire")),
        );
        let exp_ms = if raw_exp > 0 {
            Some(if raw_exp < 10_000_000_000 {
                raw_exp * 1000
            } else {
                raw_exp
            })
        } else {
            None
        };
        identity.device_identifier = Some(dev_id.clone());
        identity.device_identifier_expires_at_ms = exp_ms;
        Ok(dev_id)
    }

    pub async fn precheck(
        &self,
        identity: &mut MobileDeviceIdentity,
        raw_phone: &str,
        captcha_token: Option<&str>,
    ) -> Result<PrecheckResult, MobileError> {
        let phone = normalize_vn_phone(raw_phone)?;
        let dev_id = self.ensure_device_identifier(identity).await?;
        let now_ms = (crate::auth::now() * 1000.0) as i64;
        let inner = self.make_precheck_inner(
            identity,
            &phone,
            now_ms,
            &dev_id,
            captcha_token.unwrap_or(""),
        );
        let (status, obj, raw_text) = self
            .post_register_form("/api/register/verifyClientInfo", &inner, &identity.zcid)
            .await?;

        let ec = obj.as_ref().and_then(|v| v.get("error_code")).map(|v| json_i64(Some(v)) as i32);
        let data = obj.as_ref().and_then(|v| v.get("data"));
        let secure_url = first_non_empty_str(&[
            data.and_then(|d| d.get("secureUrl")),
            data.and_then(|d| d.get("secure_url")),
        ])
        .filter(|u| is_safe_https_url(u));

        let pwd_token = first_non_empty_str(&[
            data.and_then(|d| d.get("pwd_token")),
            data.and_then(|d| d.get("pwdToken")),
        ]);

        let searchable = obj
            .as_ref()
            .and_then(|v| serde_json::to_string(v).ok())
            .unwrap_or_else(|| raw_text.clone());

        if let Some(found_dev_id) = extract_token_prefix(&searchable, "2001.") {
            identity.device_identifier = Some(found_dev_id);
        }

        if ec == Some(2060) {
            // Chẩn đoán captcha: chỉ ghi HÌNH DẠNG (tên khoá, kiểu, độ dài; URL cắt bỏ query) — không ghi giá trị.
            fn shape(v: &Value, depth: u8) -> String {
                match v {
                    Value::Object(m) if depth < 3 => format!(
                        "{{{}}}",
                        m.iter().map(|(k, x)| format!("{k}:{}", shape(x, depth + 1))).collect::<Vec<_>>().join(",")
                    ),
                    Value::Array(a) => format!("[{}x{}]", a.len(), a.first().map(|x| shape(x, depth + 1)).unwrap_or_default()),
                    Value::String(t) if t.starts_with("http") => {
                        format!("url:{}", t.split('?').next().unwrap_or("").chars().take(120).collect::<String>())
                    }
                    Value::String(t) if t.starts_with("data:") => format!("datauri:{}:len{}", t.chars().take(22).collect::<String>(), t.len()),
                    Value::String(t) => format!("str{}", t.len()),
                    Value::Number(_) => "num".into(),
                    Value::Bool(_) => "bool".into(),
                    Value::Null => "null".into(),
                    _ => "obj".into(),
                }
            }
            let shp = obj.as_ref().map(|o| shape(o, 0)).unwrap_or_else(|| "không-JSON".into());
            eprintln!("[mobile_verify] precheck 2060 captcha hình dạng phản hồi: {shp}");
        }

        let token = if ec == Some(2060) || ec == Some(2048) {
            None
        } else {
            extract_precheck_session_token(obj.as_ref(), &searchable)
        };

        let raw_msg = obj
            .as_ref()
            .and_then(|v| v.get("error_message"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let localized_msg = match ec {
            Some(c) if c != 0 => {
                localized_auth_error(Some(c), raw_msg.as_deref()).or_else(|| raw_msg.clone())
            }
            _ => raw_msg.clone(),
        };

        Ok(PrecheckResult {
            http_status: status,
            session_token: token,
            device_identifier: identity.device_identifier.clone(),
            error_code: ec,
            error_message: localized_msg,
            raw_error_message: raw_msg,
            secure_url: if ec == Some(2048) { secure_url.clone() } else { None },
            pwd_token,
            captcha: if ec == Some(2060) {
                secure_url.zip(first_non_empty_str(&[
                    data.and_then(|d| d.get("sessionToken")),
                    data.and_then(|d| d.get("session_token")),
                ]))
                .map(|(url, session_token)| CaptchaChallenge { url, session_token })
            } else {
                None
            },
        })
    }

    pub async fn login_password(
        &self,
        identity: &mut MobileDeviceIdentity,
        raw_phone: &str,
        password: &str,
        captcha_token: Option<&str>,
    ) -> Result<(LoginOutcome, Option<PendingLoginChallenge>), MobileError> {
        let phone = normalize_vn_phone(raw_phone)?;
        if password.is_empty() {
            return Err(MobileError::InvalidArgument("Mật khẩu không được rỗng".into()));
        }
        let pre = self.precheck(identity, &phone, captcha_token).await?;
        if let Some(captcha) = pre.captcha.clone() {
            return Ok((LoginOutcome::CaptchaRequired { error_code: 2060, captcha }, None));
        }
        if let Some(url) = pre.secure_url {
            // Zalo bắt xác minh thiết bị (mã 2048). Lưu `session` trong secure_url vào challenge
            // cùng origin do máy chủ trả về để xác minh thiết bị.
            let now_ms = (crate::auth::now() * 1000.0) as i64;
            let challenge = PendingLoginChallenge::new_secure(
                phone,
                &url,
                pre.pwd_token.clone(),
                now_ms,
            );
            // Chẩn đoán (không ảnh hưởng đăng nhập): ghi các đường dẫn API trong trang xác minh công khai.
            self.probe_secure_page(&url).await;
            return Ok((
                LoginOutcome::SecureVerification {
                    secure_url: url,
                    error_code: 2048,
                },
                Some(challenge),
            ));
        }
        let Some(session_token) = pre.session_token.filter(|s| !s.trim().is_empty()) else {
            return Ok((
                LoginOutcome::Rejected {
                    error_code: pre.error_code,
                    error_message: pre
                        .error_message
                        .unwrap_or_else(|| "Precheck không cấp được session_token".into()),
                },
                None,
            ));
        };

        let dev_id = pre.device_identifier.unwrap_or_default();
        let primary_inner = self.make_password_inner(
            identity,
            &phone,
            password,
            &session_token,
            &dev_id,
            true,
        )?;
        let (_, primary_obj, primary_text) = self
            .post_register_form(
                "/api/register/activePasswordWithQuestion",
                &primary_inner,
                &identity.zcid,
            )
            .await?;

        let (primary_outcome, primary_challenge) = self.parse_login_response(
            identity,
            &phone,
            primary_obj.as_ref(),
            &primary_text,
            Some(&session_token),
        );

        match &primary_outcome {
            LoginOutcome::Authenticated { session } => {
                let hydrated = self
                    .hydrate_do_login(identity, session.clone(), &phone)
                    .await?;
                return Ok((hydrated, None));
            }
            LoginOutcome::OtpRequired { .. }
            | LoginOutcome::SecureVerification { .. }
            | LoginOutcome::CaptchaRequired { .. } => {
                if let LoginOutcome::SecureVerification { secure_url, .. } = &primary_outcome {
                    self.probe_secure_page(secure_url).await;
                }
                return Ok((primary_outcome, primary_challenge));
            }
            LoginOutcome::Rejected { error_code, .. } => {
                if *error_code != Some(2003) && error_code.is_some() {
                    return Ok((primary_outcome, None));
                }
            }
        }

        // Fallback to activeAccountByPassword with a fresh single-use session_token
        let fallback_pre = match self.precheck(identity, &phone, None).await {
            Ok(p) => p,
            Err(_) => return Ok((primary_outcome, None)),
        };
        if let Some(url) = fallback_pre.secure_url {
            let now_ms = (crate::auth::now() * 1000.0) as i64;
            let challenge = PendingLoginChallenge::new_secure(
                phone,
                &url,
                fallback_pre.pwd_token,
                now_ms,
            );
            self.probe_secure_page(&url).await;
            return Ok((
                LoginOutcome::SecureVerification {
                    secure_url: url,
                    error_code: 2048,
                },
                Some(challenge),
            ));
        }
        let Some(fallback_tok) = fallback_pre.session_token.filter(|s| !s.trim().is_empty()) else {
            return Ok((primary_outcome, None));
        };
        let fallback_dev_id = fallback_pre.device_identifier.unwrap_or(dev_id);
        let fallback_inner = self.make_password_inner(
            identity,
            &phone,
            password,
            &fallback_tok,
            &fallback_dev_id,
            false,
        )?;
        let (_, fb_obj, fb_text) = self
            .post_register_form(
                "/api/register/activeAccountByPassword",
                &fallback_inner,
                &identity.zcid,
            )
            .await?;
        let (fb_outcome, fb_challenge) = self.parse_login_response(
            identity,
            &phone,
            fb_obj.as_ref(),
            &fb_text,
            Some(&fallback_tok),
        );
        if let LoginOutcome::Authenticated { session } = fb_outcome {
            let hydrated = self.hydrate_do_login(identity, session, &phone).await?;
            return Ok((hydrated, None));
        }
        Ok((fb_outcome, fb_challenge))
    }

    pub async fn request_otp(
        &self,
        identity: &mut MobileDeviceIdentity,
        challenge: &mut PendingLoginChallenge,
        method: &str,
    ) -> Result<OtpChallengeInfo, MobileError> {
        let now_ms = (crate::auth::now() * 1000.0) as i64;
        if challenge.is_expired(now_ms) {
            return Err(MobileError::InvalidArgument(
                "Phiên đăng nhập chờ OTP đã hết hạn, vui lòng đăng nhập lại".into(),
            ));
        }
        if method.trim().eq_ignore_ascii_case("email") {
            return Err(MobileError::InvalidArgument("Phiên OTP đăng ký này không hỗ trợ email".into()));
        }
        if challenge.otp_length <= 0 {
            challenge.otp_length = 6;
        }
        let normalized_method = match method.trim().to_ascii_lowercase().as_str() {
            "recentdevice" | "recent_device" | "device" => "recentDevice",
            _ => "callOrSms",
        };
        let zotp_opt: i32 = if normalized_method == "recentDevice" { 1 } else { 0 };
        let phone = challenge.phone.clone();
        eprintln!(
            "[mobile_verify] request_otp start method={normalized_method} has_secure_session={}",
            challenge
                .secure_session
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
        );

        let pre = self.precheck(identity, &phone, None).await?;
        let Some(session_token) = pre.session_token.filter(|s| !s.trim().is_empty()) else {
            eprintln!(
                "[mobile_verify] request_otp precheck no session_token ec={:?} has_secure_url={}",
                pre.error_code,
                pre.secure_url.is_some()
            );
            if pre.error_code == Some(2048) {
                if let Some(ref url) = pre.secure_url {
                    challenge.secure_session = extract_url_query(url, "session");
                    challenge.secure_origin = Some(verification_origin(url)?);
                }
            }
            let err_msg = pre.error_message.clone().or(pre.raw_error_message.clone());
            let msg = err_msg
                .clone()
                .unwrap_or_else(|| "Chưa thể khởi tạo phiên nhận mã xác minh.".into());
            challenge.error_code = pre.error_code;
            challenge.error_message = err_msg.clone();
            challenge.method = Some(normalized_method.to_owned());
            return Ok(OtpChallengeInfo {
                sent: false,
                method: normalized_method.to_owned(),
                otp_length: challenge.otp_length,
                sms_gateway: challenge.sms_gateway.clone(),
                sms_content_hint: challenge.sms_content_hint.clone(),
                sms_format: challenge.sms_format.clone(),
                timeout_seconds: challenge.timeout_seconds,
                title: challenge.title.clone(),
                delivery_message: msg,
                error_code: pre.error_code,
                error_message: err_msg,
                secure_url: pre.secure_url,
            });
        };

        let mut current_token = session_token;
        let dev_id = pre.device_identifier.unwrap_or_default();
        let (mut obj, _) = self
            .post_get_activation_code(
                identity,
                &phone,
                &current_token,
                &dev_id,
                zotp_opt,
                challenge.is_forgot_password,
            )
            .await?;

        let mut ec = obj
            .as_ref()
            .and_then(|v| v.get("error_code"))
            .map(|v| json_i64(Some(v)) as i32);

        if ec == Some(2003) {
            if let Ok(retry_pre) = self.precheck(identity, &phone, None).await {
                if let Some(fresh_tok) = retry_pre.session_token.filter(|t| t != &current_token) {
                    current_token = fresh_tok;
                    let retry_dev = retry_pre.device_identifier.unwrap_or(dev_id);
                    let (retry_obj, _) = self
                        .post_get_activation_code(
                            identity,
                            &phone,
                            &current_token,
                            &retry_dev,
                            zotp_opt,
                            challenge.is_forgot_password,
                        )
                        .await?;
                    obj = retry_obj;
                    ec = obj
                        .as_ref()
                        .and_then(|v| v.get("error_code"))
                        .map(|v| json_i64(Some(v)) as i32);
                }
            }
        }

        let em = obj
            .as_ref()
            .and_then(|v| v.get("error_message"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let data = obj.as_ref().and_then(|v| v.get("data"));
        let zotp = data.and_then(|d| d.get("zotp"));

        let fresh_act_tok = first_non_empty_str(&[
            data.and_then(|d| d.get("activationToken")),
            data.and_then(|d| d.get("activation_token")),
            zotp.and_then(|z| z.get("activationToken")),
            zotp.and_then(|z| z.get("activation_token")),
        ]);
        eprintln!(
            "[mobile_verify] request_otp getActivationCode ec={ec:?} has_act_tok={} has_zotp={}",
            fresh_act_tok.is_some(),
            zotp.is_some()
        );
        if let Some(ref tok) = fresh_act_tok {
            challenge.activation_token = Some(tok.clone());
        } else if ec == Some(2003) {
            challenge.activation_token = None;
        }

        if let Some(vtok) = first_non_empty_str(&[
            data.and_then(|d| d.get("verificationToken")),
            data.and_then(|d| d.get("verify_token")),
            zotp.and_then(|z| z.get("verificationToken")),
            zotp.and_then(|z| z.get("verify_token")),
        ]) {
            challenge.verification_token = Some(vtok);
        } else if ec == Some(2003) {
            challenge.verification_token = None;
        }

        if let Some(ptok) = first_non_empty_str(&[data.and_then(|d| d.get("pwd_token"))]) {
            challenge.pwd_token = Some(ptok);
        }
        if let Some(at_val) = data
            .and_then(|d| d.get("activation_type").or_else(|| d.get("activationType")))
            .or_else(|| zotp.and_then(|z| z.get("activation_type").or_else(|| z.get("activationType"))))
        {
            challenge.activation_type = Some(json_i64(Some(at_val)) as i32);
        } else if challenge.activation_type.is_none() {
            challenge.activation_type = Some(if normalized_method == "recentDevice" { 6 } else { 1 });
        }
        if let Some(len_val) = data
            .and_then(|d| d.get("activationNumber").or_else(|| d.get("activation_number")))
            .or_else(|| zotp.and_then(|z| z.get("activationNumber").or_else(|| z.get("activation_number"))))
        {
            let l = json_i64(Some(len_val)) as i32;
            if l > 0 {
                challenge.otp_length = l;
            }
        }
        if let Some(gw) = first_non_empty_str(&[
            data.and_then(|d| d.get("sms_gateway")),
            data.and_then(|d| d.get("smsGateway")),
            zotp.and_then(|z| z.get("sms_gateway")),
            zotp.and_then(|z| z.get("smsGateway")),
        ]) {
            challenge.sms_gateway = Some(gw);
        }
        if let Some(hint) = first_non_empty_str(&[
            data.and_then(|d| d.get("sms_content_hint")),
            data.and_then(|d| d.get("smsContentHint")),
            zotp.and_then(|z| z.get("sms_content_hint")),
            zotp.and_then(|z| z.get("smsContentHint")),
        ]) {
            challenge.sms_content_hint = Some(hint);
        }
        if let Some(fmt) = first_non_empty_str(&[
            data.and_then(|d| d.get("sms_format")),
            data.and_then(|d| d.get("smsFormat")),
            zotp.and_then(|z| z.get("sms_format")),
            zotp.and_then(|z| z.get("smsFormat")),
        ]) {
            challenge.sms_format = Some(fmt);
        }
        if let Some(to) = data
            .and_then(|d| d.get("timeout"))
            .or_else(|| zotp.and_then(|z| z.get("timeout")))
        {
            challenge.timeout_seconds = Some(json_i64(Some(to)) as i32);
        }
        if let Some(title) = first_non_empty_str(&[
            data.and_then(|d| d.get("title")),
            zotp.and_then(|z| z.get("title")),
        ]) {
            challenge.title = Some(title);
        }
        let localized_em = match ec {
            Some(c) if c != 0 => localized_auth_error(Some(c), em.as_deref()).or(em),
            _ => em,
        };
        challenge.session_token = None;
        challenge.method = Some(normalized_method.to_owned());
        challenge.error_code = ec;
        challenge.error_message = localized_em.clone();
        challenge.created_at_ms = (crate::auth::now() * 1000.0) as i64;

        let requires_sms = challenge.sms_gateway.as_deref().is_some_and(|g| !g.is_empty())
            && (challenge.sms_content_hint.is_some() || challenge.sms_format.is_some());
        let is_sms_gw = ec == Some(2012) || ec == Some(2021) || (ec.unwrap_or(0) == 0 && requires_sms);
        let sent = (fresh_act_tok.is_some() && ec.unwrap_or(0) == 0) || is_sms_gw;

        let delivery_message = if is_sms_gw {
            let gw = challenge.sms_gateway.as_deref().unwrap_or("8066");
            let kw = challenge
                .sms_format
                .as_deref()
                .or(challenge.sms_content_hint.as_deref())
                .unwrap_or("ZALO");
            format!("Vui lòng gửi SMS \"{kw}\" tới {gw} để nhận mã xác minh {} chữ số.", challenge.otp_length)
        } else if sent {
            if normalized_method == "recentDevice" {
                format!("Đã gửi mã xác minh đến thiết bị gần đây ({} chữ số).", challenge.otp_length)
            } else {
                format!("Đã gửi yêu cầu mã xác minh qua SMS/cuộc gọi ({} chữ số).", challenge.otp_length)
            }
        } else {
            localized_em
                .clone()
                .unwrap_or_else(|| "Chưa thể gửi mã xác minh. Vui lòng thử lại.".into())
        };

        let secure_url = if ec == Some(2048) {
            first_non_empty_str(&[
                data.and_then(|d| d.get("secureUrl")),
                data.and_then(|d| d.get("secure_url")),
            ])
            .filter(|u| is_safe_https_url(u))
        } else {
            None
        };
        if let Some(ref url) = secure_url {
            challenge.secure_session = extract_url_query(url, "session");
            challenge.secure_origin = Some(verification_origin(url)?);
        }

        Ok(OtpChallengeInfo {
            sent,
            method: normalized_method.to_owned(),
            otp_length: challenge.otp_length,
            sms_gateway: challenge.sms_gateway.clone(),
            sms_content_hint: challenge.sms_content_hint.clone(),
            sms_format: challenge.sms_format.clone(),
            timeout_seconds: challenge.timeout_seconds,
            title: challenge.title.clone(),
            delivery_message,
            error_code: ec,
            error_message: localized_em,
            secure_url,
        })
    }

    async fn post_get_activation_code(
        &self,
        identity: &MobileDeviceIdentity,
        phone: &str,
        session_token: &str,
        dev_id: &str,
        zotp_opt: i32,
        is_forgot_password: bool,
    ) -> Result<(Option<Value>, String), MobileError> {
        let now_ms = (crate::auth::now() * 1000.0) as i64;
        let mut inner = self.make_precheck_inner(identity, phone, now_ms, dev_id, "");
        if let Some(map) = inner.as_object_mut() {
            map.remove("captcha_value");
            map.remove("captcha_token");
            map.insert("session_token".into(), json!(session_token));
            map.insert(
                "forget_password".into(),
                json!(if is_forgot_password { "1" } else { "0" }),
            );
            map.insert("renew_account".into(), json!("0"));
            map.insert("zotp_opt".into(), json!(zotp_opt));
        }
        let (_, obj, text) = self
            .post_register_form("/api/register/getActivationCode", &inner, &identity.zcid)
            .await?;
        Ok((obj, text))
    }

    pub async fn verify_otp(
        &self,
        identity: &mut MobileDeviceIdentity,
        challenge: &mut PendingLoginChallenge,
        code: &str,
    ) -> Result<LoginOutcome, MobileError> {
        let res = self.verify_otp_impl(identity, challenge, code).await;
        match &res {
            Ok(o) => eprintln!("[mobile_verify] verify_otp kết quả={}", login_outcome_tag(o)),
            Err(e) => eprintln!("[mobile_verify] verify_otp lỗi={e:?}"),
        }
        res
    }

    async fn verify_otp_impl(
        &self,
        identity: &mut MobileDeviceIdentity,
        challenge: &mut PendingLoginChallenge,
        code: &str,
    ) -> Result<LoginOutcome, MobileError> {
        let now_ms = (crate::auth::now() * 1000.0) as i64;
        if challenge.is_expired(now_ms) {
            return Err(MobileError::InvalidArgument(
                "Phiên xác minh OTP đã hết hạn (quá 10 phút), vui lòng đăng nhập lại".into(),
            ));
        }
        let trimmed_code = code.trim();
        if trimmed_code.is_empty() {
            return Err(MobileError::InvalidArgument("Vui lòng nhập mã xác minh OTP".into()));
        }

        let phone = challenge.phone.clone();
        let dev_id = self.ensure_device_identifier(identity).await?;
        let act_token = challenge.activation_token.as_deref().unwrap_or("").trim().to_owned();
        let initial_verif_token = challenge.verification_token.as_deref().unwrap_or("").trim().to_owned();
        let mut pwd_tok = challenge.pwd_token.clone();

        if !act_token.is_empty() {
            let now_ms = (crate::auth::now() * 1000.0) as i64;
            let ckeyset = random_ckeyset()?;
            let mut inner = self.make_precheck_inner(identity, &phone, now_ms, &dev_id, "");
            if let Some(map) = inner.as_object_mut() {
                map.remove("captcha_value");
                map.remove("captcha_token");
                map.insert("activation_value".into(), json!(trimmed_code));
                let act_type = challenge.activation_type.unwrap_or_else(|| {
                    if challenge.method.as_deref() == Some("recentDevice") { 6 } else { 1 }
                });
                map.insert("activation_type".into(), json!(act_type));
                map.insert("activation_token".into(), json!(act_token));
                map.insert(
                    "forget_password".into(),
                    json!(if challenge.is_forgot_password { "1" } else { "0" }),
                );
                map.insert("renew_account".into(), json!("0"));
                map.insert("displayname".into(), json!(""));
                map.insert("ckeyset".into(), json!(ckeyset));
                map.insert("protover".into(), json!(1));
                map.insert("log_disk".into(), json!({"free_MB": 2048, "total_MB": 65536}));
                map.insert("fresh_install".into(), json!(1));
            }
            let (_, act_obj, act_text) = self
                .post_register_form("/api/register/activeAccountByActivationCode", &inner, &identity.zcid)
                .await?;
            let (act_outcome, _) =
                self.parse_login_response(identity, &phone, act_obj.as_ref(), &act_text, None);
            eprintln!(
                "[mobile_verify] activeAccountByActivationCode ec={:?} kết quả={}",
                act_obj.as_ref().and_then(|v| v.get("error_code")).map(|v| json_i64(Some(v))),
                login_outcome_tag(&act_outcome)
            );
            if let LoginOutcome::Authenticated { session } = act_outcome {
                return self.hydrate_do_login(identity, session, &phone).await;
            }
            if matches!(act_outcome, LoginOutcome::SecureVerification { .. }) {
                challenge.activation_token = None;
                challenge.verification_token = None;
                return Ok(act_outcome);
            }

            let act_ec = act_obj
                .as_ref()
                .and_then(|v| v.get("error_code"))
                .map(|v| json_i64(Some(v)) as i32);
            if let Some(ec) = act_ec {
                if ec != 0 {
                    if ec == 2003 {
                        challenge.activation_token = None;
                        challenge.verification_token = None;
                    }
                    let em = act_obj
                        .as_ref()
                        .and_then(|v| v.get("error_message"))
                        .and_then(Value::as_str);
                    let msg = localized_auth_error(Some(ec), em)
                        .unwrap_or_else(|| format!("Xác minh OTP thất bại (mã {ec})"));
                    return Ok(LoginOutcome::Rejected {
                        error_code: Some(ec),
                        error_message: msg,
                    });
                }
            }

            let act_data = act_obj.as_ref().and_then(|v| v.get("data"));
            let act_zotp = act_data.and_then(|d| d.get("zotp"));
            let explicit_verif = first_non_empty_str(&[
                act_data.and_then(|d| d.get("verificationToken")),
                act_data.and_then(|d| d.get("verify_token")),
                act_zotp.and_then(|z| z.get("verificationToken")),
                act_zotp.and_then(|z| z.get("verify_token")),
            ]);
            if let Some(new_pwd) = first_non_empty_str(&[
                act_data.and_then(|d| d.get("pwd_token")),
                act_data.and_then(|d| d.get("pwdToken")),
            ]) {
                pwd_tok = Some(new_pwd);
            }
            let verif_to_use = explicit_verif.unwrap_or(initial_verif_token);
            if !verif_to_use.is_empty() {
                return self
                    .verify_account(
                        identity,
                        &phone,
                        None,
                        &verif_to_use,
                        pwd_tok.as_deref(),
                        trimmed_code,
                        challenge.activation_type,
                    )
                    .await;
            }
            challenge.activation_token = None;
            challenge.verification_token = None;
            return Ok(LoginOutcome::Rejected {
                error_code: Some(2003),
                error_message: localized_auth_error(Some(2003), None).unwrap(),
            });
        }

        if initial_verif_token.is_empty() {
            return Ok(LoginOutcome::Rejected {
                error_code: Some(2003),
                error_message: localized_auth_error(Some(2003), None).unwrap(),
            });
        }

        self.verify_account(
            identity,
            &phone,
            None,
            &initial_verif_token,
            pwd_tok.as_deref(),
            trimmed_code,
            challenge.activation_type,
        )
        .await
    }

    async fn verify_account(
        &self,
        identity: &mut MobileDeviceIdentity,
        phone: &str,
        password: Option<&str>,
        verification_token: &str,
        pwd_token: Option<&str>,
        activation_code: &str,
        activation_type: Option<i32>,
    ) -> Result<LoginOutcome, MobileError> {
        let dev_id = self.ensure_device_identifier(identity).await?;
        let now_ms = (crate::auth::now() * 1000.0) as i64;
        let ckeyset = random_ckeyset()?;
        let mut inner = self.make_precheck_inner(identity, phone, now_ms, &dev_id, "");
        if let Some(map) = inner.as_object_mut() {
            map.remove("captcha_value");
            map.remove("captcha_token");
            map.insert("activation_type".into(), json!(activation_type.unwrap_or(1).to_string()));
            map.insert("ckeyset".into(), json!(ckeyset));
            map.insert("protover".into(), json!(1));
            map.insert("inc_p".into(), json!("1"));
            map.insert("checkActiveCode".into(), json!(1));
            map.insert("log_disk".into(), json!({"free_MB": 2048, "total_MB": 65536}));
            map.insert("verificationToken".into(), json!(verification_token));
            map.insert("pwd_token".into(), json!(pwd_token.unwrap_or("")));
            if !activation_code.is_empty() {
                map.insert("code".into(), json!(activation_code));
            }
            if let Some(pw) = password.filter(|s| !s.is_empty()) {
                let enc_pw = encrypt_phone_bound_value(pw, phone, &self.password_key_prefix)?;
                map.insert("password".into(), json!(enc_pw));
            }
        }
        let (_, obj, text) = self
            .post_register_form("/api/register/verifyAccount", &inner, &identity.zcid)
            .await?;
        let ec = obj
            .as_ref()
            .and_then(|v| v.get("error_code"))
            .map(|v| json_i64(Some(v)) as i32);
        eprintln!("[mobile_verify] verifyAccount ec={ec:?}");
        if ec == Some(2002) || ec == Some(2003) {
            return Ok(LoginOutcome::Rejected {
                error_code: ec,
                error_message: localized_auth_error(ec, None).unwrap(),
            });
        }
        let (outcome, _) = self.parse_login_response(identity, phone, obj.as_ref(), &text, None);
        if let LoginOutcome::Authenticated { session } = outcome {
            return self.hydrate_do_login(identity, session, phone).await;
        }
        Ok(outcome)
    }

    pub async fn hydrate_do_login(
        &self,
        identity: &MobileDeviceIdentity,
        initial: MobileSession,
        phone: &str,
    ) -> Result<LoginOutcome, MobileError> {
        let needs_do_login = initial.crypt_key.is_empty()
            || !initial.has_valid_key_set()
            || initial.socket_servers.is_empty();
        if !needs_do_login {
            return Ok(LoginOutcome::Authenticated { session: initial });
        }
        let Some(raw_tok) = initial.access_token.as_deref().filter(|t| !t.is_empty()) else {
            return if initial.crypt_key.is_empty() {
                Ok(LoginOutcome::Rejected {
                    error_code: None,
                    error_message: "Chưa lấy được khoá phiên từ máy chủ. Vui lòng đăng nhập lại.".into(),
                })
            } else {
                Ok(LoginOutcome::Authenticated { session: initial })
            };
        };

        let enc_tok = encrypt_phone_bound_value(raw_tok, phone, &self.password_key_prefix)?;
        let now_ms = (crate::auth::now() * 1000.0) as i64;
        let ckeyset = random_ckeyset()?;
        let dev_id = identity.device_identifier.as_deref().unwrap_or("");
        let mut inner = self.make_precheck_inner(identity, phone, now_ms, dev_id, "");
        if let Some(map) = inner.as_object_mut() {
            map.insert("ckeyset".into(), json!(ckeyset));
            map.insert("protover".into(), json!(1));
            map.insert("inc_p".into(), json!("1"));
            map.insert("log_disk".into(), json!({"free_MB": 2048, "total_MB": 65536}));
            map.insert("token".into(), json!(enc_tok));
        }

        let resp = match self
            .post_register_form("/api/login/doLogin", &inner, &identity.zcid)
            .await
        {
            Ok(r) => Ok(r),
            Err(_) => {
                self.post_register_form("/api/login/doLogin", &inner, &identity.zcid)
                    .await
            }
        };

        let Ok((_, obj, text)) = resp else {
            return if initial.crypt_key.is_empty() {
                Ok(LoginOutcome::Rejected {
                    error_code: None,
                    error_message: "Chưa lấy được khoá phiên từ máy chủ. Vui lòng đăng nhập lại.".into(),
                })
            } else {
                Ok(LoginOutcome::Authenticated { session: initial })
            };
        };

        let (enriched, _) = self.parse_login_response(identity, phone, obj.as_ref(), &text, None);
        if let LoginOutcome::Authenticated { session: updated } = enriched {
            let mut merged = initial.clone();
            if updated.uid != 0 {
                merged.uid = updated.uid;
            }
            if !updated.session_key.is_empty() {
                merged.session_key = updated.session_key;
            }
            if !updated.crypt_key.is_empty() {
                merged.crypt_key = updated.crypt_key;
            }
            if !updated.display_name.is_empty() {
                merged.display_name = updated.display_name;
            }
            if !updated.avatar_url.is_empty() {
                merged.avatar_url = updated.avatar_url;
            }
            if updated.send_to_me_id > 0 {
                merged.send_to_me_id = updated.send_to_me_id;
            }
            if !updated.service_host_lists.is_empty() || !updated.service_hosts.is_empty() {
                let mut incoming = updated.service_host_lists;
                for (k, v) in updated.service_hosts {
                    incoming.entry(k).or_insert_with(|| vec![v]);
                }
                merged.apply_service_map(incoming, updated.service_map_synced_at_ms);
            }
            if !updated.socket_servers.is_empty() {
                merged.socket_servers = updated.socket_servers;
            }
            if updated.key_set_id.is_some() {
                merged.key_set_id = updated.key_set_id;
            }
            if updated.key_set_value.is_some() {
                merged.key_set_value = updated.key_set_value;
            }
            if updated.aes_public_id.is_some() {
                merged.aes_public_id = updated.aes_public_id;
            }
            if updated.aes_private_id.is_some() {
                merged.aes_private_id = updated.aes_private_id;
            }
            if updated.access_token.is_some() {
                merged.access_token = updated.access_token;
            }
            if updated.feed_reactions_json.is_some() {
                merged.feed_reactions_json = updated.feed_reactions_json;
            }
            merged.sanitize();
            return Ok(LoginOutcome::Authenticated { session: merged });
        }

        if initial.crypt_key.is_empty() {
            Ok(LoginOutcome::Rejected {
                error_code: None,
                error_message: "Chưa lấy được khoá phiên từ máy chủ. Vui lòng đăng nhập lại.".into(),
            })
        } else {
            Ok(LoginOutcome::Authenticated { session: initial })
        }
    }

    pub async fn refresh_key_set(&self, session: &mut MobileSession) -> Result<(), MobileError> {
        if session.is_expired() {
            return Err(MobileError::SessionExpired {
                code: session.expired_code.unwrap_or(ERR_SESSION_EXPIRED),
                message: session
                    .expired_reason
                    .clone()
                    .unwrap_or_else(|| "Phiên đã hết hạn".into()),
            });
        }
        let raw_tok = session
            .access_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| MobileError::SafetyGate("Thiếu accessToken để làm mới keySet".into()))?
            .to_owned();
        let raw_phone = session
            .login_phone
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| MobileError::SafetyGate("Thiếu loginPhone để làm mới keySet".into()))?
            .to_owned();

        let phone = normalize_vn_phone(&raw_phone).unwrap_or(raw_phone);
        let enc_tok = encrypt_phone_bound_value(&raw_tok, &phone, &self.password_key_prefix)?;
        let now_ms = (crate::auth::now() * 1000.0) as i64;
        let (imei, platform_model) = extract_zcid_identity(&session.zcid);
        let ckeyset = random_ckeyset()?;

        let inner = json!({
            "type": CLIENT_TYPE_IOS,
            "client_type": CLIENT_TYPE_IOS,
            "client_version": CLIENT_VERSION_IOS,
            "distributor": "iAPP",
            "time_zone": "+07:00",
            "language": "vi",
            "user_language": "vi",
            "iso_country_code": "VN",
            "local_time": format!("{now_ms}.000000"),
            "network": 1,
            "operator": "",
            "imei": imei,
            "advertising_id": imei,
            "jailbroken": "0",
            "model": platform_model,
            "zcid": session.zcid,
            "phone_num": phone,
            "token": enc_tok,
            "ckeyset": ckeyset,
            "protover": "1",
            "api_key": session.api_key,
            "v": API_VERSION_V3,
            "error_code_fallback": "1",
            "call_id": now_ms.to_string(),
            "encryptParams": true,
            "session_key": session.session_key,
        });

        let enc_hex = encrypt_zcid_params(&inner, &session.zcid)?;
        let mut outer = BTreeMap::new();
        outer.insert("api_key".into(), session.api_key.clone());
        outer.insert("data".into(), enc_hex);
        outer.insert("encryptParams".into(), "1".into());
        let sig = make_signature(&outer, &session.api_secret);
        outer.insert("sig".into(), sig);
        let body = form_encode_map(&outer);

        let candidates = self.resolved_register_candidates(session);
        let zcid_clean = session.zcid.strip_prefix("1_").unwrap_or(&session.zcid);
        let short_model = platform_model.split("_@").next().unwrap_or(DEFAULT_SHORT_MODEL);
        let os_ver = platform_model.split("_@").nth(1).unwrap_or(DEFAULT_IOS_VERSION);
        let ua = user_agent_for_platform(short_model, os_ver);
        let ua_ref = ua.as_str();
        let body_ref = body.as_str();
        let sk = session.session_key.as_str();
        let zcid = session.zcid.as_str();

        let env = try_host_candidates(
            &candidates,
            "Chặn host Zalo Web cho getKeySet",
            |base| async move {
                let url = format!("{}/api/helper/getKeySet?", base.trim_end_matches('/'));
                let resp = self
                    .http
                    .post(&url)
                    .header("accept", "*/*")
                    .header("user-agent", ua_ref)
                    .header("zcid", zcid_clean)
                    .header("session_key", sk)
                    .header("cookie", format!("session_key={sk}"))
                    .header("v", "v2")
                    .header("retry", "0")
                    .header("content-type", "application/x-www-form-urlencoded")
                    .body(body_ref.to_owned())
                    .send()
                    .await
                    .map_err(|e| {
                        if e.is_timeout() {
                            MobileError::Timeout(format!("getKeySet timeout: {e}"))
                        } else {
                            MobileError::Transport(format!("getKeySet request failed: {e}"))
                        }
                    })?;
                let status = resp.status();
                if crate::mobile::service_map::is_retryable_http_status(status) {
                    return Err(MobileError::Transport(format!("getKeySet HTTP {status}")));
                }
                let raw_bytes = resp
                    .bytes()
                    .await
                    .map_err(|e| MobileError::Transport(format!("getKeySet body read failed: {e}")))?;
                Self::unwrap_register_response(&raw_bytes, zcid)
            },
        )
        .await?;
        let ec = env
            .get("error_code")
            .or_else(|| env.get("e"))
            .map(|v| json_i64(Some(v)) as i32)
            .unwrap_or(0);
        if ec == ERR_SESSION_EXPIRED {
            // 102 on getKeySet means stale accessToken only; do NOT poison live chat session.
            session.access_token = None;
            return Err(MobileError::SafetyGate(
                "accessToken hết hạn khi làm mới keySet".into(),
            ));
        }
        if ec != 0 {
            let msg = env
                .get("error_message")
                .or_else(|| env.get("errMessage"))
                .and_then(Value::as_str)
                .unwrap_or("getKeySet failed");
            return Err(MobileError::Server {
                code: ec,
                message: msg.to_owned(),
            });
        }

        let data = env.get("data").unwrap_or(&Value::Null);
        let ks = data.get("keySet").unwrap_or(data);
        let ks_id = first_non_empty_str(&[
            ks.get("keySetId"),
            ks.get("key_set_id"),
            data.get("keySetId"),
        ])
        .ok_or_else(|| MobileError::Transport("getKeySet missing keySetId".into()))?;
        let ks_val = first_non_empty_str(&[
            ks.get("keySetValue"),
            ks.get("key_set_value"),
            data.get("keySetValue"),
        ])
        .ok_or_else(|| MobileError::Transport("getKeySet missing keySetValue".into()))?;
        let decoded = STANDARD
            .decode(ks_val.trim())
            .map_err(|_| MobileError::Transport("getKeySet invalid base64 keySetValue".into()))?;
        if ks_id == "0" || ks_id.len() > 255 || decoded.len() != 32 {
            return Err(MobileError::Transport("getKeySet invalid keySet length".into()));
        }

        session.key_set_id = Some(ks_id);
        session.key_set_value = Some(ks_val);
        let aes_pub = json_i64(ks.get("aesPublicId").or_else(|| data.get("aesPublicId")));
        let aes_priv = json_i64(ks.get("aesPrivateId").or_else(|| data.get("aesPrivateId")));
        if aes_pub >= 1 {
            session.aes_public_id = Some(aes_pub);
        }
        if aes_priv >= 1 {
            session.aes_private_id = Some(aes_priv);
        }
        session.sanitize();
        Ok(())
    }

    fn build_zcid_signed_outer(
        inner: &Value,
        zcid: &str,
        api_key: &str,
        api_secret: &str,
    ) -> Result<String, MobileError> {
        let enc_hex = encrypt_zcid_params(inner, zcid)?;
        let mut outer = BTreeMap::new();
        outer.insert("api_key".into(), api_key.to_owned());
        outer.insert("data".into(), enc_hex);
        outer.insert("encryptParams".into(), "1".into());
        let sig = make_signature(&outer, api_secret);
        outer.insert("sig".into(), sig);
        Ok(form_encode_map(&outer))
    }

    /// tham-khao/apk-26-11-02/java-dex4/sources/defpackage/vfl.java:236-246, xpf.java:89-112
    pub async fn fetch_remote_settings(
        &self,
        session: &MobileSession,
        keys_lv0: &[&str],
    ) -> Result<Value, MobileError> {
        if session.is_expired() {
            return Err(MobileError::SessionExpired {
                code: session.expired_code.unwrap_or(ERR_SESSION_EXPIRED),
                message: session
                    .expired_reason
                    .clone()
                    .unwrap_or_else(|| "Phiên đã hết hạn".into()),
            });
        }
        if session.session_key.trim().is_empty() {
            return Err(MobileError::SafetyGate("Thiếu session_key".into()));
        }
        let candidates = self.resolved_register_candidates(session);
        if candidates.is_empty() {
            return Err(MobileError::SafetyGate(
                "Chặn host Zalo Web cho getListZaloSettings".into(),
            ));
        }
        let list_key_lv0 = serde_json::to_string(keys_lv0)
            .map_err(|e| MobileError::InvalidArgument(format!("keys_lv0 invalid: {e}")))?;
        let now_ms = (crate::auth::now() * 1000.0) as i64;
        let (imei, platform_model) = extract_zcid_identity(&session.zcid);
        let inner = json!({
            "type": CLIENT_TYPE_IOS,
            "client_type": CLIENT_TYPE_IOS,
            "client_version": CLIENT_VERSION_IOS,
            "language": "vi",
            "user_language": "vi",
            "imei": imei,
            "model": platform_model,
            "zcid": session.zcid,
            "api_key": session.api_key,
            "v": API_VERSION_V3,
            "call_id": now_ms.to_string(),
            "encryptParams": true,
            "error_code_fallback": "1",
            "session_key": session.session_key,
            "listKeyLv0": list_key_lv0,
        });
        let body = Self::build_zcid_signed_outer(
            &inner,
            &session.zcid,
            &session.api_key,
            &session.api_secret,
        )?;
        let body_ref = body.as_str();
        let zcid_clean = session.zcid.strip_prefix("1_").unwrap_or(&session.zcid);
        let short_model = platform_model.split("_@").next().unwrap_or(DEFAULT_SHORT_MODEL);
        let os_ver = platform_model.split("_@").nth(1).unwrap_or(DEFAULT_IOS_VERSION);
        let ua = user_agent_for_platform(short_model, os_ver);
        let ua_ref = ua.as_str();
        let sk = session.session_key.as_str();
        let zcid = session.zcid.as_str();

        let (status, env) = try_host_candidates(
            &candidates,
            "Chặn host Zalo Web cho getListZaloSettings",
            |base| async move {
                let url = format!(
                    "{}/api/settings/getListZaloSettings",
                    base.trim_end_matches('/')
                );
                let resp = self
                    .http
                    .post(&url)
                    .header("accept", "*/*")
                    .header("user-agent", ua_ref)
                    .header("zcid", zcid_clean)
                    .header("session_key", sk)
                    .header("cookie", format!("session_key={sk}"))
                    .header("v", "v2")
                    .header("retry", "0")
                    .header(
                        "content-type",
                        "application/x-www-form-urlencoded; charset=utf-8",
                    )
                    .body(body_ref.to_owned())
                    .send()
                    .await
                    .map_err(|e| {
                        if e.is_timeout() {
                            MobileError::Timeout(format!("getListZaloSettings timeout: {e}"))
                        } else {
                            MobileError::Transport(format!(
                                "getListZaloSettings request failed: {e}"
                            ))
                        }
                    })?;
                let status_code = resp.status();
                if crate::mobile::service_map::is_retryable_http_status(status_code) {
                    return Err(MobileError::Transport(format!(
                        "getListZaloSettings HTTP {status_code}"
                    )));
                }
                let status = status_code.as_u16();
                let raw_bytes = resp.bytes().await.map_err(|e| {
                    MobileError::Transport(format!("getListZaloSettings body read failed: {e}"))
                })?;
                let env = Self::unwrap_register_response(&raw_bytes, zcid)?;
                Ok((status, env))
            },
        )
        .await?;
        let ec = env
            .get("error_code")
            .or_else(|| env.get("e"))
            .map(|v| json_i64(Some(v)) as i32)
            .unwrap_or(if (200..300).contains(&status) { 0 } else { status as i32 });
        if ec == ERR_SESSION_EXPIRED || ec == ERR_FEMC_INVALID_SESSION {
            return Err(MobileError::SessionExpired {
                code: ec,
                message: env
                    .get("error_message")
                    .or_else(|| env.get("errMessage"))
                    .and_then(Value::as_str)
                    .unwrap_or("Phiên đã hết hạn")
                    .to_owned(),
            });
        }
        if ec != 0 {
            let msg = env
                .get("error_message")
                .or_else(|| env.get("errMessage"))
                .and_then(Value::as_str)
                .unwrap_or("getListZaloSettings failed");
            return Err(MobileError::Server {
                code: ec,
                message: msg.to_owned(),
            });
        }
        Ok(env)
    }

    /// tham-khao/zolakit/Sources/ZolaKit/ZolaClient.swift:1591-1641
    pub async fn fetch_mobile_friends(
        &self,
        session: &MobileSession,
    ) -> Result<Vec<Value>, MobileError> {
        if session.is_expired() {
            return Err(MobileError::SessionExpired {
                code: session.expired_code.unwrap_or(ERR_SESSION_EXPIRED),
                message: session
                    .expired_reason
                    .clone()
                    .unwrap_or_else(|| "Phiên đã hết hạn".into()),
            });
        }
        if session.session_key.trim().is_empty() {
            return Err(MobileError::SafetyGate("Thiếu session_key".into()));
        }
        if !session.zcid_is_native {
            return Err(MobileError::SafetyGate(
                "Phiên không có zcid native cho api/friend/loginfriend".into(),
            ));
        }
        let friend_host_is_loopback =
            crate::mobile::service_map::is_loopback_http_url(&session.friend_host);
        let service_map_has_loopback = ["friend", "friend_talk_s", "friend_talk"].iter().any(|k| {
            session
                .service_hosts
                .get(*k)
                .is_some_and(|u| crate::mobile::service_map::is_loopback_http_url(u))
                || session.service_host_lists.get(*k).is_some_and(|list| {
                    list.iter()
                        .any(|u| crate::mobile::service_map::is_loopback_http_url(u))
                })
        });
        let defaults: Vec<&str> = if friend_host_is_loopback {
            vec![&session.friend_host]
        } else if service_map_has_loopback || cfg!(test) {
            Vec::new()
        } else {
            vec![&session.friend_host, DEFAULT_FRIEND_HOST]
        };
        let candidates = session.resolved_service_hosts(
            &["friend", "friend_talk_s", "friend_talk"],
            &defaults,
        );
        if candidates.is_empty() {
            return Err(MobileError::SafetyGate(
                "Chặn host Zalo Web cho loginfriend".into(),
            ));
        }
        let now_ms = (crate::auth::now() * 1000.0) as i64;
        let inner = json!({
            "api_key": session.api_key,
            "call_id": now_ms,
            "v": API_VERSION_V3,
            "error_code_fallback": "1",
            "client_type": CLIENT_TYPE_IOS,
            "client_version": CLIENT_VERSION_IOS,
            "session_key": session.session_key,
            "avtSize": 120,
            "avatarSize": 120,
            "actiontime": 1,
            "type": CLIENT_TYPE_IOS,
            "isSorted": 1,
        });
        let qs = Self::build_zcid_signed_outer(
            &inner,
            &session.zcid,
            &session.api_key,
            &session.api_secret,
        )?;
        let qs_ref = qs.as_str();
        let zcid_clean = session.zcid.strip_prefix("1_").unwrap_or(&session.zcid);
        let (_, platform_model) = extract_zcid_identity(&session.zcid);
        let short_model = platform_model.split("_@").next().unwrap_or(DEFAULT_SHORT_MODEL);
        let os_ver = platform_model.split("_@").nth(1).unwrap_or(DEFAULT_IOS_VERSION);
        let ua = user_agent_for_platform(short_model, os_ver);
        let ua_ref = ua.as_str();
        let sk = session.session_key.as_str();
        let zcid = session.zcid.as_str();

        let (status, mut env) = try_host_candidates(
            &candidates,
            "Chặn host Zalo Web cho loginfriend",
            |friend_base| async move {
                let url = format!(
                    "{}/api/friend/loginfriend?{qs_ref}",
                    friend_base.trim_end_matches('/')
                );
                let resp = self
                    .http
                    .get(&url)
                    .header("accept", "*/*")
                    .header("user-agent", ua_ref)
                    .header("zcid", zcid_clean)
                    .header("session_key", sk)
                    .header("cookie", format!("session_key={sk}"))
                    .header("v", "v2")
                    .header("retry", "0")
                    .send()
                    .await
                    .map_err(|e| {
                        if e.is_timeout() {
                            MobileError::Timeout(format!("loginfriend timeout: {e}"))
                        } else {
                            MobileError::Transport(format!("loginfriend request failed: {e}"))
                        }
                    })?;
                let status_code = resp.status();
                if crate::mobile::service_map::is_retryable_http_status(status_code) {
                    return Err(MobileError::Transport(format!(
                        "loginfriend HTTP {status_code}"
                    )));
                }
                let status = status_code.as_u16();
                let raw_bytes = resp
                    .bytes()
                    .await
                    .map_err(|e| MobileError::Transport(format!("loginfriend body read failed: {e}")))?;
                let env = Self::unwrap_register_response(&raw_bytes, zcid)?;
                Ok((status, env))
            },
        )
        .await?;
        let ec = env
            .get("error_code")
            .or_else(|| env.get("e"))
            .map(|v| json_i64(Some(v)) as i32)
            .unwrap_or(if (200..300).contains(&status) { 0 } else { status as i32 });
        if ec == ERR_SESSION_EXPIRED || ec == ERR_FEMC_INVALID_SESSION {
            return Err(MobileError::SessionExpired {
                code: ec,
                message: env
                    .get("error_message")
                    .or_else(|| env.get("errMessage"))
                    .and_then(Value::as_str)
                    .unwrap_or("Phiên đã hết hạn")
                    .to_owned(),
            });
        }
        if ec != 0 {
            let msg = env
                .get("error_message")
                .or_else(|| env.get("errMessage"))
                .and_then(Value::as_str)
                .unwrap_or("loginfriend failed");
            return Err(MobileError::Server {
                code: ec,
                message: msg.to_owned(),
            });
        }

        if let Some(data_str) = env.get("data").and_then(Value::as_str).map(str::to_owned) {
            let replacement = if is_hex(&data_str) {
                decrypt_zcid_params(&data_str, &session.zcid).ok()
            } else {
                serde_json::from_str::<Value>(&data_str).ok()
            };
            if let Some(rep) = replacement {
                if let Some(m) = env.as_object_mut() {
                    m.insert("data".into(), rep);
                }
            }
        }

        let empty_arr: Vec<Value> = Vec::new();
        let raw_list = if let Some(arr) = env.get("data").and_then(Value::as_array) {
            arr
        } else if let Some(data_obj) = env.get("data").and_then(Value::as_object) {
            ["friends", "data", "list", "items"]
                .iter()
                .find_map(|k| data_obj.get(*k).and_then(Value::as_array))
                .unwrap_or(&empty_arr)
        } else {
            &empty_arr
        };

        let mut friends = Vec::with_capacity(raw_list.len());
        for item in raw_list {
            let uid = json_i64(
                item.get("userId")
                    .or_else(|| item.get("uid"))
                    .or_else(|| item.get("id"))
                    .or_else(|| item.get("zaloId")),
            );
            if uid <= 0 {
                continue;
            }
            let dpn = first_non_empty_str(&[
                item.get("displayName"),
                item.get("dName"),
                item.get("dpn"),
                item.get("dname"),
                item.get("display_name"),
                item.get("zaloName"),
                item.get("zalo_name"),
                item.get("uname"),
                item.get("username"),
                item.get("name"),
            ])
            .unwrap_or_else(|| format!("UID {uid}"));
            let avt = first_non_empty_str(&[item.get("avatar"), item.get("avt")])
                .unwrap_or_default();
            friends.push(json!({
                "uid": uid,
                "dpn": dpn,
                "avt": avt,
            }));
        }
        Ok(friends)
    }

    pub fn unwrap_register_response(raw: &[u8], zcid: &str) -> Result<Value, MobileError> {
        let body = gunzip_or_inflate(raw, DEFAULT_MAX_DECOMPRESS_BYTES)
            .unwrap_or_else(|| raw.to_vec());
        let mut obj: Value = serde_json::from_slice(&body)
            .map_err(|e| MobileError::Transport(format!("non-JSON register response: {e}")))?;

        if let Some(data_hex) = obj.get("data").and_then(Value::as_str).map(str::to_owned) {
            if data_hex.len() > 32 && is_hex(&data_hex) {
                if let Ok(mut clear) = decrypt_zcid_params(&data_hex, zcid) {
                    if let Some(id_hex) = clear.get("identifier").and_then(Value::as_str).map(str::to_owned) {
                        if id_hex.len() > 16 && is_hex(&id_hex) {
                            if let Ok(simple_info) = decrypt_zcid_prefix_cbc_or_ecb(&id_hex, zcid) {
                                if let Some(m) = clear.as_object_mut() {
                                    m.insert("simpleInfo".into(), simple_info);
                                }
                            }
                        }
                    }
                    if let Some(zotp_raw) = clear.get("zotp").cloned() {
                        if let Some(zotp_val) = unwrap_zotp_value(&zotp_raw, zcid) {
                            if let Some(m) = clear.as_object_mut() {
                                m.insert("zotp".into(), zotp_val);
                            }
                        }
                    }
                    if let Some(root_m) = obj.as_object_mut() {
                        root_m.insert("data".into(), clear);
                    }
                }
            }
        } else if let Some(zotp_raw) = obj.get("data").and_then(|d| d.get("zotp")).cloned() {
            if let Some(zotp_val) = unwrap_zotp_value(&zotp_raw, zcid) {
                if let Some(d_map) = obj.get_mut("data").and_then(Value::as_object_mut) {
                    d_map.insert("zotp".into(), zotp_val);
                }
            }
        }

        if let Some(top_zotp) = obj.get("zotp").cloned() {
            if let Some(zotp_val) = unwrap_zotp_value(&top_zotp, zcid) {
                if let Some(root_m) = obj.as_object_mut() {
                    let data_entry = root_m
                        .entry("data")
                        .or_insert_with(|| Value::Object(Default::default()));
                    if let Some(d_map) = data_entry.as_object_mut() {
                        d_map.insert("zotp".into(), zotp_val);
                    }
                }
            }
        }
        Ok(obj)
    }

    fn two_fa_url(&self, challenge: &PendingLoginChallenge, path: &str) -> Result<String, MobileError> {
        if challenge.is_expired((crate::auth::now() * 1000.0) as i64) {
            return Err(MobileError::SessionExpired { code: 102, message: "Phiên làm việc đã hết hạn, vui lòng đăng nhập lại. (102)".into() });
        }
        let client = self.for_challenge(challenge)?;
        let query = challenge.secure_query.as_deref().filter(|q| !q.is_empty())
            .ok_or_else(|| MobileError::InvalidArgument("Thiếu query xác minh; hãy đăng nhập lại".into()))?;
        Ok(format!("{}{path}?{query}", client.verify_host.as_deref().unwrap_or_default()))
    }

    pub async fn fetch_2fa_methods(&self, challenge: &PendingLoginChallenge) -> Result<Vec<TwoFaMethod>, MobileError> {
        let url = self.two_fa_url(challenge, "/2fa")?;
        let html = self.http.get(url).header("User-Agent", UA_UX_HTTP).timeout(Duration::from_secs(10)).send().await
            .map_err(|_| MobileError::Transport("Không tải được cách xác minh 2FA".into()))?
            .error_for_status().map_err(|_| MobileError::Transport("Trang 2FA trả HTTP lỗi".into()))?
            .text().await.map_err(|_| MobileError::Transport("Không đọc được trang 2FA".into()))?;
        let methods = parse_two_fa_methods(&html);
        if methods.is_empty() {
            return Err(MobileError::InvalidArgument("Trang 2FA không có phương thức khả dụng; phiên có thể đã hết hạn".into()));
        }
        Ok(methods)
    }

    async fn post_2fa(&self, challenge: &PendingLoginChallenge, path: &str, body: Value, selecting: bool) -> Result<Value, MobileError> {
        let url = self.two_fa_url(challenge, path)?;
        let raw = self.http.post(url).header("User-Agent", UA_UX_HTTP)
            .header("Content-Type", "application/json").body(body.to_string()).timeout(Duration::from_secs(15)).send().await
            .map_err(|_| MobileError::Transport("Không gửi được yêu cầu 2FA".into()))?
            .error_for_status().map_err(|_| MobileError::Transport("API 2FA trả HTTP lỗi".into()))?
            .bytes().await.map_err(|_| MobileError::Transport("Không đọc được API 2FA".into()))?;
        let result: Value = serde_json::from_slice(&raw).map_err(|_| MobileError::Transport("API 2FA không trả JSON".into()))?;
        let code = result.get("error_code").and_then(Value::as_i64)
            .and_then(|n| i32::try_from(n).ok())
            .ok_or_else(|| MobileError::Transport("API 2FA thiếu error_code hợp lệ".into()))?;
        if code != 0 {
            let message = if code == 102 {
                "Phiên làm việc đã hết hạn, vui lòng đăng nhập lại. (102)".to_owned()
            } else if selecting {
                format!("Phương thức hiện không còn khả dụng ({code})")
            } else {
                format!("{} ({code})", result.get("error_message").and_then(Value::as_str).unwrap_or("Lỗi xác minh"))
            };
            return Err(if code == 102 { MobileError::SessionExpired { code, message } } else { MobileError::Server { code, message } });
        }
        Ok(result)
    }

    pub async fn select_2fa_method(&self, challenge: &PendingLoginChallenge, method: i32) -> Result<(), MobileError> {
        self.post_2fa(challenge, "/api/v1/2fa/methods", json!({"method": method}), true).await?;
        // Chẩn đoán không được làm yêu cầu gửi mã vượt timeout của giao diện.
        let _ = tokio::time::timeout(Duration::from_secs(4), self.probe_otp_input(challenge, method)).await;
        Ok(())
    }

    pub async fn probe_otp_input(&self, challenge: &PendingLoginChallenge, method: i32) {
        let Ok(url) = self.two_fa_url(challenge, "/otp-input") else { return };
        // Probe chỉ ghi các tên khoá đã biết và đường dẫn tĩnh; không ghi JS hoặc giá trị.
        let url = format!("{url}&method={method}");
        if let Ok(response) = self.http.get(&url).header("User-Agent", UA_UX_HTTP).timeout(Duration::from_secs(10)).send().await {
            if let Ok(html) = response.text().await {
                let keys: Vec<_> = TWO_FA_TOKEN_KEYS.iter().chain(["result", "data", "error_code", "delegateActionToNativeApp"].iter())
                    .filter(|key| html.contains(**key)).copied().collect();
                eprintln!("[mobile_verify] otp-input js keys={keys:?}");
                // Dùng probe cũ để tìm đường dẫn inline và script cùng origin.
            }
        }
        self.probe_secure_page(&url).await;
    }

    pub async fn verify_2fa_code(&self, challenge: &mut PendingLoginChallenge, method: i32, code: &str) -> Result<(), MobileError> {
        if code.trim().is_empty() {
            return Err(MobileError::InvalidArgument("Chưa nhập mã xác minh".into()));
        }
        let result = self.post_2fa(challenge, "/api/v1/2fa/verify", json!({"method": method, "code": code.trim()}), false).await?;
        let data = result.get("result").and_then(|r| r.get("data")).or_else(|| result.get("data"));
        if let Some(token) = data.and_then(|v| two_fa_token(v, 0)) {
            challenge.verified_token = Some(token);
            return Ok(());
        }
        eprintln!("[mobile_verify] 2fa verify result shape={}", two_fa_shape(&result, 0));
        Err(MobileError::InvalidArgument("Máy chủ đã xác minh nhưng result.data chưa có token được nhận diện; đã log hình dạng để phân tích tiếp".into()))
    }

    /// Chẩn đoán: tải trang `secure_url` + script cùng origin, ghi vào log các đường dẫn API tìm thấy.
    /// Chỉ ghi ĐƯỜNG DẪN — không ghi session/token/nội dung trang. Mọi lỗi bị bỏ qua.
    async fn probe_secure_page(&self, secure_url: &str) {
        let Ok(origin) = verification_origin(secure_url) else { return };
        let get = |u: String| {
            let http = self.http.clone();
            async move {
                let r = http
                    .get(&u)
                    .header("User-Agent", UA_UX_HTTP)
                    .header("Accept-Encoding", "identity")
                    .timeout(std::time::Duration::from_secs(10))
                    .send()
                    .await
                    .ok()?;
                let st = r.status().as_u16();
                let t = r.text().await.ok()?;
                Some((st, t))
            }
        };
        let Some((st, html)) = get(secure_url.to_owned()).await else {
            eprintln!("[mobile_verify] probe: không tải được trang xác minh");
            return;
        };
        let path_of = |url: &str| reqwest::Url::parse(url).map(|u| u.path().to_owned()).unwrap_or_default();
        eprintln!("[mobile_verify] probe origin={origin} page_path={} status={st} bytes={}", path_of(secure_url), html.len());
        let mut scripts: Vec<String> = Vec::new();
        for part in html.split("src=\"").skip(1) {
            if let Some(end) = part.find('"') {
                let src = &part[..end];
                if src.contains(".js") {
                    let abs = if src.starts_with("http") { src.to_owned() } else if src.starts_with('/') { format!("{origin}{src}") } else { continue };
                    if verification_origin(&abs).ok().as_deref() == Some(origin.as_str()) && !scripts.contains(&abs) {
                        scripts.push(abs);
                    }
                }
            }
        }
        let scan = |text: &str, found: &mut Vec<String>| {
            for m in text.split(|c: char| c == '"' || c == '\'' || c == '`' || c == ' ').filter(|w| {
                w.starts_with('/')
                    && w.len() < 90
                    && (w.contains("/api/") || w.contains("verify") || w.contains("otp") || w.contains("email") || w.contains("call"))
                    && w.chars().all(|c| c.is_ascii_alphanumeric() || "/_-.".contains(c))
            }) {
                if !found.iter().any(|f| f == m) {
                    found.push(m.to_owned());
                }
            }
        };
        let mut found: Vec<String> = Vec::new();
        scan(&html, &mut found);
        for u in scripts.iter().take(6) {
            if let Some((_, js)) = get(u.clone()).await {
                eprintln!("[mobile_verify] probe script={} bytes={}", path_of(u), js.len());
                scan(&js, &mut found);
            }
        }
        found.truncate(80);
        eprintln!("[mobile_verify] probe paths={found:?}");
    }

    /// POST form-urlencoded tới origin của secure_url trong challenge.
    /// Khác post_register_form: KHÔNG mã hoá zcid, body là form thường theo JS main-3.0.1.js.
    /// Trả về JSON đã parse (envelope thô — người gọi tự lấy status/token/verifyToken).
    async fn post_verify_api(
        &self,
        path: &str,
        params: &[(&str, &str)],
    ) -> Result<Value, MobileError> {
        let body = form_encode_pairs(params);
        let host = self.verify_host.as_deref().ok_or_else(||
            MobileError::InvalidArgument("Thiếu host xác minh từ secure_url; hãy đăng nhập lại".into()))?;
        let url = format!("{host}{path}");
        let resp = self
            .http
            .post(&url)
            .header("Content-Type", "application/x-www-form-urlencoded; charset=utf-8")
            .header("User-Agent", UA_UX_HTTP)
            .header("Accept", "application/json")
            .header("Accept-Encoding", "identity")
            .body(body)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    MobileError::Timeout(format!("verify request timeout on {path}: {e}"))
                } else {
                    MobileError::Transport(format!("verify request failed on {path}: {e}"))
                }
            })?;
        let status = resp.status().as_u16();
        let text = resp
            .text()
            .await
            .map_err(|e| MobileError::Transport(format!("read verify response on {path}: {e}")))?;
        let parsed = serde_json::from_str::<Value>(&text);
        let body_log = match &parsed {
            Ok(val) => redact_verify_json_for_log(val),
            Err(_) => text.chars().take(400).collect::<String>(),
        };
        eprintln!("[mobile_verify] {path} http={status} body={body_log}");
        parsed.map_err(|e| MobileError::Server {
            code: 0,
            message: format!(
                "verify {path} trả JSON lỗi (http {status}): {e}; body={}",
                text.chars().take(200).collect::<String>()
            ),
        })
    }

    fn parse_qr_payload(resp: &Value) -> Result<Option<VerifyQrData>, MobileError> {
        let token = vfield_str(resp, &["token"]);
        let qr_image = vfield_str(resp, &["qr_image", "qrImage", "image"]);
        if let Some(ref img) = qr_image {
            if !is_safe_qr_image_url(img) {
                return Err(MobileError::Server {
                    code: 0,
                    message: "Ảnh mã QR từ máy chủ không hợp lệ (đã chặn)".into(),
                });
            }
        }
        let remain = vfield_i64(resp, &["remain_secs", "remainSecs", "expire_in"]).unwrap_or(120);
        match (token, qr_image) {
            (Some(tok), Some(img)) if remain > 0 => Ok(Some(VerifyQrData {
                token: tok,
                qr_image: img,
                remain_secs: remain,
            })),
            _ => Ok(None),
        }
    }

    pub async fn start_verify_qr(
        &self,
        session: &str,
        force_new: bool,
        existing_token: Option<&str>,
    ) -> Result<VerifyQrData, MobileError> {
        let _ = self
            .post_verify_api("/verify/v3/api/check-session", &[("session", session)])
            .await;
        if force_new {
            if let Some(old) = existing_token.map(str::trim).filter(|s| !s.is_empty()) {
                let _ = self
                    .post_verify_api(
                        "/verify/v3/api/qr/reset-verify-result",
                        &[("t", old), ("session", session)],
                    )
                    .await;
            }
        } else {
            let info_resp = self
                .post_verify_api("/verify/v3/api/qr/get-qr-info", &[("session", session)])
                .await?;
            if let Some(qr) = Self::parse_qr_payload(&info_resp)? {
                return Ok(qr);
            }
        }
        let gen_resp = self
            .post_verify_api("/verify/v3/api/qr/generate", &[("session", session)])
            .await?;
        Self::parse_qr_payload(&gen_resp)?.ok_or_else(|| MobileError::Server {
            code: 0,
            message: "verify qr/generate không trả token/qr_image hợp lệ".into(),
        })
    }

    pub async fn check_verify_qr_status(
        &self,
        session: &str,
        token: &str,
    ) -> Result<VerifyQrStatus, MobileError> {
        let res = self
            .post_verify_api(
                "/verify/v3/api/qr/get-verify-result",
                &[("t", token), ("session", session)],
            )
            .await?;
        let ten_ban = vfield(&res, "verifiedFriend")
            .and_then(|f| f.get("name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let ec = vfield_i64(&res, &["error_code", "errorCode"]);
        let em = vfield_str(&res, &["error_message", "errorMessage", "message"]);
        let status = vfield_i64(&res, &["status"]);

        match status {
            Some(VERIFY_STATUS_SCANNED) => {
                let verify_token =
                    vfield_str(&res, &["verifyToken", "verify_token", "access_token"]).ok_or_else(
                        || MobileError::Server {
                            code: 0,
                            message: "đã duyệt nhưng thiếu verifyToken".into(),
                        },
                    )?;
                Ok(VerifyQrStatus::Scanned {
                    verify_token,
                    ten_ban,
                })
            }
            Some(VERIFY_STATUS_REJECTED) => Ok(VerifyQrStatus::Rejected {
                ten_ban,
                error_message: em,
            }),
            Some(VERIFY_STATUS_WAITING) => {
                if ec.is_some_and(|c| c != 0) {
                    Ok(VerifyQrStatus::Expired { error_message: em })
                } else {
                    Ok(VerifyQrStatus::Waiting)
                }
            }
            Some(_) | None => {
                if ec.is_some_and(|c| c != 0) || status.is_some() {
                    Ok(VerifyQrStatus::Expired { error_message: em })
                } else {
                    Ok(VerifyQrStatus::Waiting)
                }
            }
        }
    }

    pub async fn fetch_verify_question(
        &self,
        session: &str,
    ) -> Result<VerifyQuestionResult, MobileError> {
        let _ = self
            .post_verify_api("/verify/v3/api/check-session", &[("session", session)])
            .await;
        let res = self
            .post_verify_api("/verify/v3/api/seq/get-question", &[("session", session)])
            .await?;
        let ec = vfield_i64(&res, &["error_code", "errorCode"]).unwrap_or(0);
        let em = vfield_str(&res, &["error_message", "errorMessage", "message"]);
        if ec == -1001 {
            if let Some(access_token) =
                vfield_str(&res, &["access_token", "accessToken", "verifyToken"])
            {
                return Ok(VerifyQuestionResult::AlreadyVerified { access_token });
            }
        }
        if ec == -1002 {
            let enabled_qr = vfield(&res, "enabled_qr")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            return Ok(VerifyQuestionResult::Exhausted {
                error_code: -1002,
                error_message: em.unwrap_or_else(|| {
                    "Hãy sử dụng mã kích hoạt để tiếp tục đăng nhập".into()
                }),
                enabled_qr,
            });
        }
        if ec != 0 {
            return Ok(VerifyQuestionResult::Error {
                error_code: ec,
                error_message: em
                    .unwrap_or_else(|| format!("Lỗi lấy câu hỏi bảo mật ({ec})")),
            });
        }
        let question_type = vfield(&res, "question_type")
            .or_else(|| vfield(&res, "questionType"))
            .and_then(|v| match v {
                Value::String(s) => {
                    let t = s.trim();
                    if t.is_empty() { None } else { Some(t.to_owned()) }
                }
                Value::Number(n) => n.as_i64().map(|i| i.to_string()),
                _ => None,
            })
            .unwrap_or_else(|| "friend".to_owned());
        let raw_choices = vfield(&res, "choices")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut choices = Vec::with_capacity(raw_choices.len());
        for item in raw_choices {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let value = obj
                .get("value")
                .and_then(|v| match v {
                    Value::String(s) => {
                        let t = s.trim();
                        if t.is_empty() { None } else { Some(t.to_owned()) }
                    }
                    Value::Number(n) => n.as_i64().map(|i| i.to_string()),
                    _ => None,
                })
                .unwrap_or_default();
            if value.is_empty() {
                continue;
            }
            let title = obj
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| value.clone());
            let thumb = obj
                .get("thumb")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|t| is_safe_https_url(t))
                .map(str::to_owned);
            choices.push(VerifyQuestionChoice {
                value,
                title,
                thumb,
            });
        }
        if choices.is_empty() {
            return Ok(VerifyQuestionResult::Error {
                error_code: 0,
                error_message: em.unwrap_or_else(|| {
                    "Máy chủ không trả về danh sách bạn bè để xác minh".into()
                }),
            });
        }
        Ok(VerifyQuestionResult::Question {
            question_type,
            choices,
        })
    }

    pub async fn submit_verify_answer(
        &self,
        session: &str,
        question_type: &str,
        answers: &[String],
    ) -> Result<VerifyAnswerResult, MobileError> {
        let mut pairs: Vec<(&str, &str)> = Vec::with_capacity(2 + answers.len());
        pairs.push(("session", session));
        pairs.push(("question_type", question_type));
        for a in answers {
            pairs.push(("answers", a.as_str()));
        }
        let res = self
            .post_verify_api("/verify/v3/api/seq/answer", &pairs)
            .await?;
        let ec = vfield_i64(&res, &["error_code", "errorCode"]).unwrap_or(0);
        let em = vfield_str(&res, &["error_message", "errorMessage", "message"]);
        let access_token = vfield_str(&res, &["access_token", "accessToken", "verifyToken"]);
        eprintln!(
            "[mobile_verify] seq/answer format=repeated_key ec={ec} has_token={}",
            access_token.is_some()
        );
        if let Some(tok) = access_token {
            return Ok(VerifyAnswerResult::Verified { access_token: tok });
        }
        let enabled_qr = vfield(&res, "enabled_qr")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        match ec {
            -1003 => Ok(VerifyAnswerResult::WrongAnswer {
                error_code: -1003,
                error_message: em
                    .unwrap_or_else(|| "Bạn đã trả lời sai câu hỏi bảo mật".into()),
            }),
            -1002 => Ok(VerifyAnswerResult::Exhausted {
                error_code: -1002,
                error_message: em.unwrap_or_else(|| {
                    "Hãy sử dụng mã kích hoạt để tiếp tục đăng nhập".into()
                }),
                enabled_qr,
            }),
            -2 => Ok(VerifyAnswerResult::SessionInvalid {
                error_code: -2,
                error_message: em.unwrap_or_else(|| {
                    "Phiên xác minh không hợp lệ hoặc đã hết hạn".into()
                }),
            }),
            _ => Ok(VerifyAnswerResult::Error {
                error_code: ec,
                error_message: em
                    .unwrap_or_else(|| format!("Trả lời câu hỏi bảo mật thất bại ({ec})")),
            }),
        }
    }

    /// Poll luồng xác minh thiết bị qua QR tới khi người dùng duyệt. Trả về `verifyToken`.
    /// Nếu đã có `existing_qr_token` từ bước lấy QR UI thì dùng lại trực tiếp, KHÔNG gọi `qr/generate`.
    async fn poll_verify_result(
        &self,
        session: &str,
        existing_qr_token: Option<&str>,
    ) -> Result<String, MobileError> {
        let token = match existing_qr_token.map(str::trim).filter(|s| !s.is_empty()) {
            Some(t) => t.to_owned(),
            None => {
                let _ = self
                    .post_verify_api("/verify/v3/api/check-session", &[("session", session)])
                    .await;
                let gen_resp = self
                    .post_verify_api("/verify/v3/api/qr/generate", &[("session", session)])
                    .await?;
                vfield_str(&gen_resp, &["token"]).ok_or_else(|| MobileError::Server {
                    code: 0,
                    message: "verify qr/generate không trả token".into(),
                })?
            }
        };
        // poll get-verify-result tới SCANNED (tối đa ~2 phút)
        for _ in 0..40_u32 {
            match self.check_verify_qr_status(session, &token).await? {
                VerifyQrStatus::Scanned { verify_token, .. } => return Ok(verify_token),
                VerifyQrStatus::Rejected { .. } => {
                    return Err(MobileError::Server {
                        code: 0,
                        message: "Yêu cầu xác minh bị từ chối trên thiết bị tin cậy".into(),
                    });
                }
                VerifyQrStatus::Expired { error_message } => {
                    return Err(MobileError::Server {
                        code: 0,
                        message: error_message.unwrap_or_else(|| {
                            "Mã QR xác minh đã hết hạn, vui lòng lấy mã mới.".into()
                        }),
                    });
                }
                VerifyQrStatus::Waiting => {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                }
            }
        }
        Err(MobileError::Timeout(
            "Hết thời gian chờ duyệt thiết bị (2 phút). Hãy duyệt trên điện thoại rồi thử lại.".into(),
        ))
    }

    pub async fn complete_secure_with_token(
        &self,
        identity: &mut MobileDeviceIdentity,
        raw_phone: &str,
        password: &str,
        pwd_token: Option<&str>,
        token: &str,
    ) -> Result<LoginOutcome, MobileError> {
        let phone = normalize_vn_phone(raw_phone)?;
        let trimmed_token = token.trim();
        if trimmed_token.is_empty() {
            return Err(MobileError::InvalidArgument(
                "Thiếu token xác minh để hoàn tất đăng nhập.".into(),
            ));
        }
        eprintln!(
            "[mobile_verify] complete_secure_with_token trying H0 verifyAccount (token_len={})",
            trimmed_token.len()
        );
        if let Ok(LoginOutcome::Authenticated { session }) = self
            .verify_account(
                identity,
                &phone,
                Some(password),
                trimmed_token,
                pwd_token,
                "",
                Some(1),
            )
            .await
        {
            return Ok(LoginOutcome::Authenticated { session });
        }
        eprintln!("[mobile_verify] H0 verifyAccount chưa đăng nhập được → thử H1/H2");

        // H1: precheck lại — thiết bị có thể đã được tin, cấp session_token.
        let pre = self.precheck(identity, &phone, None).await?;
        let (session_token, dev_id) = match pre.session_token.filter(|s| !s.trim().is_empty()) {
            Some(tok) => (tok, pre.device_identifier.clone().unwrap_or_default()),
            None => {
                // H2: dùng verifyToken làm session_token.
                eprintln!("[mobile_verify] precheck sau duyệt chưa cấp token → dùng verifyToken làm session_token");
                (
                    trimmed_token.to_owned(),
                    pre.device_identifier.clone().unwrap_or_default(),
                )
            }
        };

        let inner =
            self.make_password_inner(identity, &phone, password, &session_token, &dev_id, true)?;
        let (_, obj, text) = self
            .post_register_form("/api/register/activePasswordWithQuestion", &inner, &identity.zcid)
            .await?;
        let (outcome, _) =
            self.parse_login_response(identity, &phone, obj.as_ref(), &text, Some(&session_token));
        match outcome {
            LoginOutcome::Authenticated { session } => {
                self.hydrate_do_login(identity, session, &phone).await
            }
            other => Ok(other),
        }
    }

    /// Hoàn tất đăng nhập SAU khi thiết bị được duyệt (mã 2048). Dùng `verified_token` nếu đã có,
    /// nếu chưa thì poll `verify_qr_token` (hoặc tạo mới nếu chưa có) rồi hoàn tất qua `complete_secure_with_token`.
    pub async fn complete_secure_login(
        &self,
        identity: &mut MobileDeviceIdentity,
        raw_phone: &str,
        password: &str,
        challenge: &PendingLoginChallenge,
    ) -> Result<LoginOutcome, MobileError> {
        let verify_token = match challenge
            .verified_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(tok) => tok.to_owned(),
            None => {
                let session = challenge
                    .secure_session
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        MobileError::InvalidArgument(
                            "Thiếu phiên xác minh (secure_session). Hãy đăng nhập lại.".into(),
                        )
                    })?;
                self.for_challenge(challenge)?.poll_verify_result(session, challenge.verify_qr_token.as_deref())
                    .await?
            }
        };
        self.complete_secure_with_token(
            identity,
            raw_phone,
            password,
            challenge.pwd_token.as_deref(),
            &verify_token,
        )
        .await
    }

    async fn post_register_form(
        &self,
        path: &str,
        inner: &Value,
        zcid: &str,
    ) -> Result<(u16, Option<Value>, String), MobileError> {
        let data_hex = encrypt_zcid_params(inner, zcid)?;
        let mut outer = BTreeMap::new();
        outer.insert("api_key".into(), self.api_key.clone());
        outer.insert("data".into(), data_hex);
        outer.insert("encryptParams".into(), "1".into());
        let sig = make_signature(&outer, &self.api_secret);
        outer.insert("sig".into(), sig);
        let body = form_encode_map(&outer);

        let url = format!("{}{}", self.register_host, path);
        let zcid_clean = zcid.strip_prefix("1_").unwrap_or(zcid);

        let resp = self
            .http
            .post(&url)
            .header("Content-Type", "application/x-www-form-urlencoded; charset=utf-8")
            .header("User-Agent", UA_UX_HTTP)
            .header("zcid", zcid_clean)
            .header("v", "v2")
            .header("retry", "0")
            .header("Accept-Encoding", "identity")
            .body(body)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    MobileError::Timeout(format!("register request timeout on {path}: {e}"))
                } else {
                    MobileError::Transport(format!("register request failed on {path}: {e}"))
                }
            })?;

        let status = resp.status().as_u16();
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| MobileError::Transport(format!("read response failed on {path}: {e}")))?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let parsed = Self::unwrap_register_response(&bytes, zcid).ok();
        Ok((status, parsed, text))
    }

    fn make_precheck_inner(
        &self,
        identity: &MobileDeviceIdentity,
        phone: &str,
        now_ms: i64,
        dev_id: &str,
        captcha_token: &str,
    ) -> Value {
        json!({
            "type": CLIENT_TYPE_IOS,
            "client_type": CLIENT_TYPE_IOS,
            "client_version": CLIENT_VERSION_IOS,
            "distributor": "iAPP",
            "width": identity.width,
            "height": identity.height,
            "heap": 314,
            "time_zone": "+07:00",
            "language": "vi",
            "user_language": "vi",
            "iso_country_code": "VN",
            "local_time": format!("{now_ms}.000000"),
            "network": 1,
            "operator": "",
            "imei": identity.idfa,
            "advertising_id": identity.idfa,
            "jailbroken": "0",
            "model": identity.platform_model,
            "device_name": identity.device_name,
            "zcid": identity.zcid,
            "device_identifier": dev_id,
            "phone_num": phone,
            "captcha_value": "",
            "captcha_token": captcha_token,
            "source_action": 0,
            "source_switch": 0,
            "src_type": 1,
            "fresh_install": 1,
            "api_key": self.api_key,
            "v": API_VERSION_V3,
            "error_code_fallback": "1",
            "call_id": now_ms.to_string(),
            "encryptParams": true,
        })
    }

    fn make_password_inner(
        &self,
        identity: &MobileDeviceIdentity,
        phone: &str,
        password: &str,
        session_token: &str,
        dev_id: &str,
        with_question: bool,
    ) -> Result<Value, MobileError> {
        let now_ms = (crate::auth::now() * 1000.0) as i64;
        let ckeyset = random_ckeyset()?;
        let enc_pw = encrypt_phone_bound_value(password, phone, &self.password_key_prefix)?;
        let mut inner = json!({
            "source_switch": 0,
            "session_token": session_token,
            "client_version": CLIENT_VERSION_IOS,
            "client_type": CLIENT_TYPE_IOS,
            "local_time": format!("{now_ms}.000000"),
            "inc_p": "1",
            "advertising_id": identity.idfa,
            "distributor": "iAPP",
            "zcid": identity.zcid,
            "call_id": now_ms.to_string(),
            "network": 1,
            "operator": "",
            "type": CLIENT_TYPE_IOS,
            "activation_type": "1",
            "ckeyset": ckeyset,
            "jailbroken": "0",
            "encryptParams": true,
            "source_action": 0,
            "device_identifier": dev_id,
            "height": identity.height,
            "log_disk": {"free_MB": 2048, "total_MB": 65536},
            "model": identity.platform_model,
            "checkActiveCode": 1,
            "captcha_value": "",
            "captcha_token": "",
            "user_language": "vi",
            "iso_country_code": "VN",
            "time_zone": "+07:00",
            "protover": 1,
            "phone_num": phone,
            "api_key": self.api_key,
            "fresh_install": 1,
            "v": API_VERSION_V3,
            "error_code_fallback": "1",
            "language": "vi",
            "heap": 314,
            "imei": identity.idfa,
            "password": enc_pw,
            "width": identity.width,
            "device_name": identity.device_name,
        });
        if with_question {
            if let Some(map) = inner.as_object_mut() {
                map.insert("question_type".into(), json!(""));
                map.insert("answer_type".into(), json!(""));
                map.insert("answer_value".into(), json!(""));
            }
        }
        Ok(inner)
    }

    fn parse_login_response(
        &self,
        identity: &MobileDeviceIdentity,
        phone: &str,
        obj: Option<&Value>,
        text: &str,
        consumed_session_token: Option<&str>,
    ) -> (LoginOutcome, Option<PendingLoginChallenge>) {
        let ec = obj
            .and_then(|v| v.get("error_code"))
            .map(|v| json_i64(Some(v)) as i32);
        let em = obj
            .and_then(|v| v.get("error_message"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let data = obj.and_then(|v| v.get("data"));

        if ec.unwrap_or(0) == 0 {
            if let Some(d) = data {
                let sk = d
                    .get("session_key")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                let uid = json_i64(d.get("user_id"));
                if !sk.is_empty() && uid > 0 {
                    let ck_raw = first_non_empty_str(&[
                        d.get("CrypKey"),
                        d.get("crypt_key"),
                        d.get("cryptKey"),
                        d.get("crypt_key_b64"),
                    ])
                    .unwrap_or_default();
                    let ck_trimmed = ck_raw.trim();
                    let crypt_key = match STANDARD.decode(ck_trimmed) {
                        Ok(b64) if b64.len() == 16 => b64,
                        _ if ck_raw.len() == 16 => ck_raw.into_bytes(),
                        _ if ck_trimmed.len() == 16 => ck_trimmed.as_bytes().to_vec(),
                        _ => Vec::new(),
                    };

                    let profile = d.get("profile");
                    let simple_info = d.get("simpleInfo");
                    let display_name = first_non_empty_str(&[
                        profile.and_then(|p| p.get("dpn")),
                        profile.and_then(|p| p.get("display_name")),
                        profile.and_then(|p| p.get("displayName")),
                        simple_info.and_then(|s| s.get("dname")),
                        simple_info.and_then(|s| s.get("displayName")),
                        d.get("user_name"),
                        d.get("display_name"),
                        d.get("displayName"),
                    ])
                    .unwrap_or_default();

                    let avatar_url = first_non_empty_str(&[
                        profile.and_then(|p| p.get("avt")),
                        profile.and_then(|p| p.get("avatar")),
                        simple_info.and_then(|s| s.get("avatar_url")),
                        simple_info.and_then(|s| s.get("avt")),
                        d.get("avatar"),
                        d.get("avt"),
                    ])
                    .unwrap_or_default();

                    let send_to_me_id = json_i64(
                        d.get("send2me_id")
                            .or_else(|| d.get("send_to_me_id"))
                            .or_else(|| d.get("sendToMeId"))
                            .or_else(|| profile.and_then(|p| p.get("send2me_id"))),
                    );
                    let mut service_host_lists = parse_service_host_lists(
                        d.get("zpw_service_map_v3")
                            .or_else(|| d.get("zpw_service_map_new"))
                            .or_else(|| d.get("zpw_service_map")),
                    );
                    if let Some(settings) = d.get("settings") {
                        let upload_urls =
                            crate::mobile::service_map::extract_upload_config_urls(settings);
                        if !upload_urls.is_empty() {
                            service_host_lists.insert("upload_config".to_owned(), upload_urls);
                        }
                        let domain_hosts =
                            crate::mobile::service_map::extract_domain_config_hosts(settings);
                        for (k, urls) in domain_hosts {
                            service_host_lists.entry(k).or_insert(urls);
                        }
                    }
                    let ks_obj = d.get("keySet");
                    let key_set_id = first_non_empty_str(&[
                        ks_obj.and_then(|k| k.get("keySetId")),
                        d.get("keySetId"),
                    ])
                    .filter(|s| s != "0");
                    let key_set_value = first_non_empty_str(&[
                        ks_obj.and_then(|k| k.get("keySetValue")),
                        d.get("keySetValue"),
                    ]);
                    let aes_pub = json_i64(
                        ks_obj
                            .and_then(|k| k.get("aesPublicId"))
                            .or_else(|| d.get("aesPublicId"))
                            .or_else(|| d.get("aes_public_id")),
                    );
                    let aes_priv = json_i64(
                        ks_obj
                            .and_then(|k| k.get("aesPrivateId"))
                            .or_else(|| d.get("aesPrivateId"))
                            .or_else(|| d.get("aes_private_id")),
                    );
                    let socket_servers = parse_socket_servers(
                        d.get("socketServers").or_else(|| d.get("socket_servers")),
                    );
                    let access_token = first_non_empty_str(&[d.get("token")]);
                    let feed_reactions_json = d.get("settings").and_then(|settings| {
                        if let Some(fr) = settings
                            .get("social")
                            .and_then(|s| s.get("feed_reactions"))
                            .or_else(|| settings.get("social@feed_reactions"))
                        {
                            serde_json::to_string(fr).ok()
                        } else if crate::mobile::timeline::parse_feed_reactions_config(settings).is_some() {
                            serde_json::to_string(settings).ok()
                        } else {
                            None
                        }
                    });
                    let mut session = MobileSession {
                        uid,
                        session_key: sk.to_owned(),
                        crypt_key,
                        zcid: identity.zcid.clone(),
                        zcid_is_native: true,
                        api_key: self.api_key.clone(),
                        api_secret: self.api_secret.clone(),
                        display_name,
                        avatar_url,
                        femc_host: DEFAULT_FEMC_HOST.to_owned(),
                        mfetch_host: DEFAULT_MFETCH_HOST.to_owned(),
                        group_api_host: DEFAULT_GROUP_API_HOST.to_owned(),
                        tapi_host: DEFAULT_TAPI_HOST.to_owned(),
                        friend_host: DEFAULT_FRIEND_HOST.to_owned(),
                        failover_url: DEFAULT_FAILOVER_HOST.to_owned(),
                        failover_url_e2ee: DEFAULT_FAILOVER_URL_E2EE.to_owned(),
                        send_to_me_id: if send_to_me_id > 0 {
                            send_to_me_id
                        } else {
                            DEFAULT_SEND_TO_ME_ID
                        },
                        group_ids: Vec::new(),
                        session_box_tokens: BTreeMap::new(),
                        service_hosts: BTreeMap::new(),
                        service_host_lists: BTreeMap::new(),
                        service_map_synced_at_ms: 0,
                        socket_servers,
                        key_set_id,
                        key_set_value,
                        aes_public_id: if aes_pub >= 1 { Some(aes_pub) } else { None },
                        aes_private_id: if aes_priv >= 1 { Some(aes_priv) } else { None },
                        access_token,
                        login_phone: Some(phone.to_owned()),
                        expired_code: None,
                        expired_reason: None,
                        feed_reactions_json,
                    };
                    if !service_host_lists.is_empty() {
                        session.apply_service_map(service_host_lists, 0);
                    }
                    session.sanitize();
                    return (LoginOutcome::Authenticated { session }, None);
                }
            }
        }

        if ec == Some(2048) {
            if let Some(secure_url) = first_non_empty_str(&[
                data.and_then(|d| d.get("secureUrl")),
                data.and_then(|d| d.get("secure_url")),
            ])
            .filter(|u| is_safe_https_url(u))
            {
                let pwd_tok = first_non_empty_str(&[
                    data.and_then(|d| d.get("pwd_token")),
                    data.and_then(|d| d.get("pwdToken")),
                ]);
                let now_ms = (crate::auth::now() * 1000.0) as i64;
                let challenge = PendingLoginChallenge::new_secure(
                    phone.to_owned(),
                    &secure_url,
                    pwd_tok,
                    now_ms,
                );
                return (
                    LoginOutcome::SecureVerification {
                        secure_url,
                        error_code: 2048,
                    },
                    Some(challenge),
                );
            }
            return (
                LoginOutcome::Rejected {
                    error_code: Some(2048),
                    error_message: localized_auth_error(Some(2048), em.as_deref()).unwrap(),
                },
                None,
            );
        }

        let otp_keys = [
            "verificationToken",
            "verify_token",
            "otp",
            "pwd_token",
            "verify_methods",
            "activation_token",
            "activationToken",
            "zotp",
        ];
        let present: Vec<String> = data
            .and_then(Value::as_object)
            .map(|m| {
                otp_keys
                    .iter()
                    .filter(|&&k| m.contains_key(k) && !m[k].is_null())
                    .map(|&k| k.to_owned())
                    .collect()
            })
            .unwrap_or_default();

        if present.is_empty() && matches!(ec, Some(2036) | Some(2052)) {
            let msg = localized_auth_error(ec, em.as_deref())
                .unwrap_or_else(|| "Đăng nhập bị từ chối".into());
            return (
                LoginOutcome::Rejected {
                    error_code: ec,
                    error_message: msg,
                },
                None,
            );
        }

        let is_otp_ec = matches!(ec, Some(2012) | Some(2021) | Some(2034) | Some(2037));
        if !present.is_empty() || is_otp_ec {
            let fields = if present.is_empty() {
                vec!["verification_required".to_owned()]
            } else {
                present
            };
            let zotp = data.and_then(|d| d.get("zotp"));
            let verif_tok = first_non_empty_str(&[
                data.and_then(|d| d.get("verificationToken")),
                data.and_then(|d| d.get("verify_token")),
                zotp.and_then(|z| z.get("verificationToken")),
                zotp.and_then(|z| z.get("verify_token")),
            ]);
            let pwd_tok = first_non_empty_str(&[data.and_then(|d| d.get("pwd_token"))]);
            let act_tok = first_non_empty_str(&[
                data.and_then(|d| d.get("activation_token")),
                data.and_then(|d| d.get("activationToken")),
                zotp.and_then(|z| z.get("activation_token")),
                zotp.and_then(|z| z.get("activationToken")),
            ]);
            let fresh_session_tok = first_non_empty_str(&[
                data.and_then(|d| d.get("session_token")),
                data.and_then(|d| d.get("sessionToken")),
                data.and_then(|d| d.get("request_session_key")),
                data.and_then(|d| d.get("requestSessionKey")),
            ])
            .filter(|t| Some(t.as_str()) != consumed_session_token);
            let act_type = data
                .and_then(|d| d.get("activation_type").or_else(|| d.get("activationType")))
                .or_else(|| zotp.and_then(|z| z.get("activation_type").or_else(|| z.get("activationType"))))
                .map(|v| json_i64(Some(v)) as i32);
            let sms_gateway = first_non_empty_str(&[
                data.and_then(|d| d.get("sms_gateway")),
                data.and_then(|d| d.get("smsGateway")),
                zotp.and_then(|z| z.get("sms_gateway")),
                zotp.and_then(|z| z.get("smsGateway")),
            ]);
            let sms_content_hint = first_non_empty_str(&[
                data.and_then(|d| d.get("sms_content_hint")),
                data.and_then(|d| d.get("smsContentHint")),
                zotp.and_then(|z| z.get("sms_content_hint")),
                zotp.and_then(|z| z.get("smsContentHint")),
            ]);
            let sms_format = first_non_empty_str(&[
                data.and_then(|d| d.get("sms_format")),
                data.and_then(|d| d.get("smsFormat")),
                zotp.and_then(|z| z.get("sms_format")),
                zotp.and_then(|z| z.get("smsFormat")),
            ]);
            let raw_otp_len = data
                .and_then(|d| d.get("activationNumber").or_else(|| d.get("activation_number")))
                .or_else(|| zotp.and_then(|z| z.get("activationNumber").or_else(|| z.get("activation_number"))))
                .map(|v| json_i64(Some(v)) as i32)
                .unwrap_or(6);
            let otp_length = if raw_otp_len > 0 { raw_otp_len } else { 6 };
            let timeout_seconds = data
                .and_then(|d| d.get("timeout"))
                .or_else(|| zotp.and_then(|z| z.get("timeout")))
                .map(|v| json_i64(Some(v)) as i32);
            let title = first_non_empty_str(&[
                data.and_then(|d| d.get("title")),
                zotp.and_then(|z| z.get("title")),
            ]);
            let now_ms = (crate::auth::now() * 1000.0) as i64;
            let localized_em = match ec {
                Some(c) if c != 0 => localized_auth_error(Some(c), em.as_deref()).or(em),
                _ => em,
            };
            let challenge = PendingLoginChallenge {
                phone: phone.to_owned(),
                fields: fields.clone(),
                session_token: fresh_session_tok,
                verification_token: verif_tok,
                pwd_token: pwd_tok,
                activation_token: act_tok,
                activation_type: act_type,
                method: None,
                is_forgot_password: false,
                error_code: ec,
                error_message: localized_em.clone(),
                otp_length,
                sms_gateway: sms_gateway.clone(),
                sms_content_hint: sms_content_hint.clone(),
                sms_format,
                timeout_seconds,
                title,
                created_at_ms: now_ms,
                secure_session: None,
                secure_origin: None,
                secure_query: None,
                verify_qr_token: None,
                verified_token: None,
                seq_question_type: None,
                seq_choices: Vec::new(),
            };
            return (
                LoginOutcome::OtpRequired {
                    fields,
                    error_code: ec,
                    error_message: localized_em,
                    otp_length,
                    sms_gateway,
                    sms_content_hint,
                },
                Some(challenge),
            );
        }

        let fallback_preview: String = text.chars().take(160).collect();
        let msg = localized_auth_error(ec, em.as_deref())
            .or(em)
            .unwrap_or(fallback_preview);
        (
            LoginOutcome::Rejected {
                error_code: ec,
                error_message: msg,
            },
            None,
        )
    }
}

pub fn build_http_client(proxy_path: Option<&Path>) -> Result<reqwest::Client, MobileError> {
    let mut builder = reqwest::Client::builder()
        .dns_resolver(std::sync::Arc::new(crate::mobile::service_map::SinkholeGuardDns))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none());
    if let Some(path) = proxy_path {
        if let Some(proxy_url) = crate::proxy::active_url(path) {
            let proxy = reqwest::Proxy::all(&proxy_url)
                .map_err(|e| MobileError::Transport(format!("invalid proxy URL: {e}")))?;
            builder = builder.proxy(proxy);
        }
    }
    builder
        .build()
        .map_err(|e| MobileError::Transport(format!("build reqwest client failed: {e}")))
}

pub fn build_streaming_http_client(proxy_path: Option<&Path>) -> Result<reqwest::Client, MobileError> {
    let mut builder = reqwest::Client::builder()
        .dns_resolver(std::sync::Arc::new(crate::mobile::service_map::SinkholeGuardDns))
        .connect_timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none());
    if let Some(path) = proxy_path {
        if let Some(proxy_url) = crate::proxy::active_url(path) {
            let proxy = reqwest::Proxy::all(&proxy_url)
                .map_err(|e| MobileError::Transport(format!("invalid proxy URL: {e}")))?;
            builder = builder.proxy(proxy);
        }
    }
    builder
        .build()
        .map_err(|e| MobileError::Transport(format!("build reqwest client failed: {e}")))
}

fn form_encode(s: &str) -> String {
    utf8_percent_encode(s, FORM_SAFE).to_string()
}

/// Phương thức đọc từ trang 2FA công khai; số method do máy chủ quyết định.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct TwoFaMethod {
    pub id: String,
    pub method: i32,
    pub label: String,
}

const TWO_FA_TOKEN_KEYS: [&str; 7] = ["access_token", "token", "verifyToken", "verify_token", "activation_token", "accessToken", "activationToken"];

fn two_fa_token(value: &Value, depth: u8) -> Option<String> {
    if depth > 8 { return None; }
    let map = value.as_object()?;
    for key in TWO_FA_TOKEN_KEYS {
        if let Some(token) = map.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            return Some(token.to_owned());
        }
    }
    map.values().find_map(|v| two_fa_token(v, depth + 1))
}

fn two_fa_shape(value: &Value, depth: u8) -> String {
    if depth > 5 { return "…".into(); }
    match value {
        Value::Object(map) => format!("{{{}}}", map.iter().take(40).map(|(k, v)| {
            // Only schema-like keys: dynamic keys may themselves contain secrets.
            let safe = if k.len() <= 48 && k.chars().all(|c| c.is_ascii_alphabetic() || c == '_') { k.as_str() } else { "<key>" };
            format!("{safe}:{}", two_fa_shape(v, depth + 1))
        }).collect::<Vec<_>>().join(",")),
        Value::Array(a) => format!("array({})", a.len()),
        Value::String(_) => "string".into(), Value::Number(_) => "number".into(),
        Value::Bool(_) => "bool".into(), Value::Null => "null".into(),
    }
}

// Read HTML attributes without assuming order, quote style or a fixed method number.
fn two_fa_attrs(tag: &str) -> BTreeMap<String, String> {
    let mut attrs = BTreeMap::new();
    let mut rest = tag.trim_start_matches('/').trim_start();
    rest = rest.trim_start_matches(|c: char| !c.is_ascii_whitespace());
    while !rest.trim().is_empty() {
        rest = rest.trim_start();
        let n = rest.find(|c: char| c.is_ascii_whitespace() || c == '=' || c == '/').unwrap_or(rest.len());
        if n == 0 { break; }
        let key = rest[..n].to_ascii_lowercase();
        rest = rest[n..].trim_start();
        let mut value = String::new();
        if let Some(r) = rest.strip_prefix('=') {
            rest = r.trim_start();
            if let Some(quote) = rest.chars().next().filter(|c| *c == '\'' || *c == '"') {
                rest = &rest[1..];
                let end = rest.find(quote).unwrap_or(rest.len());
                value = rest[..end].to_owned();
                rest = rest.get(end + 1..).unwrap_or("");
            } else {
                let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
                value = rest[..end].to_owned(); rest = &rest[end..];
            }
        }
        attrs.insert(key, value);
    }
    attrs
}

fn parse_two_fa_methods(html: &str) -> Vec<TwoFaMethod> {
    let mut methods = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        rest = &rest[start + 1..];
        // Respect '>' inside quoted attributes.
        let mut quote = None;
        let end = rest.char_indices().find_map(|(i, c)| {
            if let Some(q) = quote { if c == q { quote = None; } }
            else if c == '\'' || c == '"' { quote = Some(c); }
            else if c == '>' { return Some(i); }
            None
        });
        let Some(end) = end else { break };
        let tag = &rest[..end];
        let attrs = two_fa_attrs(tag);
        rest = &rest[end + 1..];
        let Some(id) = attrs.get("id").filter(|id| ["btn_email", "btn_auto_otp", "btn_manual_otp"].contains(&id.as_str())) else { continue };
        let Some(method) = attrs.get("method").and_then(|v| v.parse::<i32>().ok()) else { continue };
        let name = tag.split_whitespace().next().unwrap_or("button");
        let close = format!("</{name}>");
        let inner = rest.split(&close).next().unwrap_or("");
        let mut text = String::new(); let mut in_tag = false;
        for c in inner.chars() { match c { '<' => in_tag = true, '>' => { in_tag = false; text.push(' '); }, _ if !in_tag => text.push(c), _ => {} } }
        let label = text.replace("&amp;", "&").replace("&nbsp;", " ").replace("&#39;", "'").replace("&quot;", "\"");
        let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
        if !label.is_empty() { methods.push(TwoFaMethod { id: id.clone(), method, label }); }
    }
    methods
}

/// Origin xác minh phải là HTTPS (HTTP loopback chỉ trong test).
fn verification_origin(raw: &str) -> Result<String, MobileError> {
    let url = reqwest::Url::parse(raw).map_err(|_| MobileError::InvalidArgument("secure_url không hợp lệ".into()))?;
    let https = url.scheme() == "https";
    #[cfg(test)]
    let https = https || (url.scheme() == "http" && url.host_str() == Some("127.0.0.1"));
    if !https || url.host_str().is_none() || !url.username().is_empty() || url.password().is_some() {
        return Err(MobileError::InvalidArgument("secure_url phải là HTTPS và không chứa thông tin đăng nhập".into()));
    }
    Ok(url.origin().ascii_serialization())
}
/// Trạng thái poll qr/get-verify-result (từ JS main-3.0.1.js): 0=đang chờ, 1=đã quét+duyệt, 2=từ chối.
const VERIFY_STATUS_WAITING: i64 = 0;
const VERIFY_STATUS_SCANNED: i64 = 1;
const VERIFY_STATUS_REJECTED: i64 = 2;

/// Lấy giá trị một tham số truy vấn trong URL (vd `session` trong secure_url). None nếu không có.
fn extract_url_query(url: &str, key: &str) -> Option<String> {
    let q = url.split_once('?').map(|(_, q)| q).unwrap_or("");
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return percent_encoding::percent_decode_str(v)
                    .decode_utf8()
                    .ok()
                    .map(|s| s.into_owned())
                    .filter(|s| !s.is_empty());
            }
        }
    }
    None
}

fn form_encode_map(params: &BTreeMap<String, String>) -> String {
    params
        .iter()
        .map(|(k, v)| format!("{}={}", form_encode(k), form_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

fn form_encode_pairs(params: &[(&str, &str)]) -> String {
    params
        .iter()
        .map(|(k, v)| format!("{}={}", form_encode(k), form_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

pub(crate) fn is_safe_https_url(raw: &str) -> bool {
    let s = raw.trim();
    if s.is_empty() || s.bytes().any(|b| b.is_ascii_control() || b.is_ascii_whitespace()) {
        return false;
    }
    let Some(prefix) = s.get(..8) else {
        return false;
    };
    if !prefix.eq_ignore_ascii_case("https://") {
        return false;
    }
    let rest = &s[8..];
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    !authority.is_empty() && !authority.contains('@')
}

pub(crate) fn is_safe_qr_image_url(raw: &str) -> bool {
    let s = raw.trim();
    if s.is_empty() || s.bytes().any(|b| b.is_ascii_control() || b.is_ascii_whitespace()) {
        return false;
    }
    if is_safe_https_url(s) {
        return true;
    }
    let Some(prefix) = s.get(..11) else {
        return false;
    };
    if !prefix.eq_ignore_ascii_case("data:image/") {
        return false;
    }
    let rest = &s[11..];
    let Some((ext, after_semi)) = rest.split_once(';') else {
        return false;
    };
    let ext_lower = ext.to_ascii_lowercase();
    if !matches!(ext_lower.as_str(), "png" | "jpeg" | "jpg" | "webp" | "gif") {
        return false;
    }
    let Some(b64_prefix) = after_semi.get(..7) else {
        return false;
    };
    if !b64_prefix.eq_ignore_ascii_case("base64,") {
        return false;
    }
    let b64 = &after_semi[7..];
    !b64.is_empty()
        && b64
            .bytes()
            .all(|b| matches!(b, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'+' | b'/' | b'='))
}

fn redact_verify_value(v: &Value) -> Value {
    match v {
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, val) in map {
                let is_secret = matches!(
                    k.as_str(),
                    "token"
                        | "verifyToken"
                        | "verify_token"
                        | "access_token"
                        | "accessToken"
                        | "qr_image"
                        | "qrImage"
                        | "image"
                );
                if is_secret {
                    if let Some(s) = val.as_str() {
                        out.insert(k.clone(), json!(format!("<redacted:len={}>", s.len())));
                        continue;
                    }
                }
                out.insert(k.clone(), redact_verify_value(val));
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(redact_verify_value).collect()),
        other => other.clone(),
    }
}

fn redact_verify_json_for_log(v: &Value) -> String {
    let redacted = redact_verify_value(v);
    let serialized = serde_json::to_string(&redacted).unwrap_or_default();
    serialized.chars().take(400).collect()
}

fn vfield<'a>(v: &'a Value, k: &str) -> Option<&'a Value> {
    v.get(k).or_else(|| v.get("data").and_then(|d| d.get(k)))
}

fn vfield_str(v: &Value, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(s) = vfield(v, k).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn vfield_i64(v: &Value, keys: &[&str]) -> Option<i64> {
    for k in keys {
        let Some(val) = vfield(v, k) else {
            continue;
        };
        match val {
            Value::Number(n) => {
                if let Some(i) = n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)) {
                    return Some(i);
                }
            }
            Value::String(s) => {
                if let Ok(i) = s.trim().parse::<i64>() {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

fn random_ckeyset() -> Result<String, MobileError> {
    let mut bytes = [0_u8; 8];
    getrandom::fill(&mut bytes[..4])
        .map_err(|_| MobileError::Crypto("getrandom failed for ckeyset".into()))?;
    Ok(STANDARD.encode(bytes))
}

fn unwrap_zotp_value(raw: &Value, zcid: &str) -> Option<Value> {
    if raw.is_object() {
        return Some(raw.clone());
    }
    let s = raw.as_str()?.trim();
    if s.is_empty() {
        return None;
    }
    if s.starts_with('{') {
        if let Ok(val) = serde_json::from_str::<Value>(s) {
            if val.is_object() {
                return Some(val);
            }
        }
    }
    if s.len() > 16 && is_hex(s) {
        return decrypt_zcid_prefix_cbc_or_ecb(s, zcid)
            .ok()
            .or_else(|| decrypt_zcid_params(s, zcid).ok());
    }
    None
}

fn extract_precheck_session_token(obj: Option<&Value>, searchable: &str) -> Option<String> {
    let data = obj.and_then(|v| v.get("data"));
    let zotp = data.and_then(|d| d.get("zotp"));
    if let Some(tok) = first_non_empty_str(&[
        data.and_then(|d| d.get("session_token")),
        data.and_then(|d| d.get("sessionToken")),
        data.and_then(|d| d.get("request_session_key")),
        data.and_then(|d| d.get("requestSessionKey")),
        data.and_then(|d| d.get("token")),
        zotp.and_then(|z| z.get("session_token")),
        zotp.and_then(|z| z.get("sessionToken")),
    ]) {
        return Some(tok);
    }
    extract_token_prefix(searchable, "zk")
}

fn extract_token_prefix(text: &str, prefix: &str) -> Option<String> {
    let mut idx = 0_usize;
    while let Some(found) = text[idx..].find(prefix) {
        let start = idx + found;
        let rest = &text[start..];
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+' | '/')))
            .unwrap_or(rest.len());
        let candidate = &rest[..end];
        if candidate.contains('.') && candidate.len() > prefix.len() + 2 {
            return Some(candidate.to_owned());
        }
        idx = start + prefix.len();
    }
    None
}

fn first_non_empty_str(candidates: &[Option<&Value>]) -> Option<String> {
    for c in candidates {
        if let Some(Value::String(s)) = c {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn json_i64(val: Option<&Value>) -> i64 {
    match val {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(0),
        Some(Value::Bool(b)) => i64::from(*b),
        _ => 0,
    }
}

async fn try_host_candidates<T, F, Fut>(
    candidates: &[String],
    empty_err: &str,
    mut op: F,
) -> Result<T, MobileError>
where
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = Result<T, MobileError>>,
{
    let mut last_err: Option<MobileError> = None;
    for base in candidates {
        if is_forbidden_web_host(base) {
            continue;
        }
        match op(base.clone()).await {
            Ok(val) => return Ok(val),
            Err(err) if crate::mobile::service_map::is_retryable_host_error(&err) => {
                last_err = Some(err);
            }
            Err(err) => return Err(err),
        }
    }
    Err(last_err.unwrap_or_else(|| MobileError::SafetyGate(empty_err.to_owned())))
}

fn normalize_and_validate_service_url(raw: &str, is_friend: bool) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = if trimmed.starts_with("//") {
        format!("https:{trimmed}")
    } else {
        trimmed.to_owned()
    };
    if is_forbidden_web_host(&candidate) {
        return None;
    }
    let parsed = reqwest::Url::parse(&candidate).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return None;
    }
    let out = if is_friend {
        normalize_friend_host(&candidate)
    } else {
        candidate
    };
    if is_forbidden_web_host(&out) {
        return None;
    }
    Some(out)
}

fn parse_service_host_lists(raw: Option<&Value>) -> BTreeMap<String, Vec<String>> {
    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let Some(obj) = raw.and_then(Value::as_object) else {
        return map;
    };
    for (k, v) in obj {
        let is_friend = matches!(k.as_str(), "friend" | "friend_talk" | "friend_talk_s");
        let mut urls = Vec::new();
        if let Some(arr) = v.as_array() {
            for s in arr.iter().filter_map(Value::as_str) {
                if let Some(url) = normalize_and_validate_service_url(s, is_friend) {
                    urls.push(url);
                }
            }
        } else if let Some(s) = v.as_str() {
            if let Some(url) = normalize_and_validate_service_url(s, is_friend) {
                urls.push(url);
            }
        }
        if !urls.is_empty() {
            map.insert(k.clone(), urls);
        }
    }
    sanitize_service_host_lists(map)
}

#[allow(dead_code)]
fn parse_service_hosts(raw: Option<&Value>) -> BTreeMap<String, String> {
    let map = parse_service_host_lists(raw)
        .into_iter()
        .filter_map(|(k, mut list)| {
            if list.is_empty() {
                None
            } else {
                Some((k, list.swap_remove(0)))
            }
        })
        .collect();
    sanitize_service_hosts(map)
}

fn parse_socket_servers(raw: Option<&Value>) -> Vec<SocketServerEntry> {
    let Some(arr) = raw.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        let Some(m) = item.as_object() else { continue };
        let host_name = first_non_empty_str(&[m.get("hostName"), m.get("host")])
            .unwrap_or_default();
        if host_name.is_empty() {
            continue;
        }
        let host_port = json_i64(m.get("hostPort").or_else(|| m.get("port"))) as u16;
        let key = json_i64(m.get("key")) as i32;
        let pub_key = first_non_empty_str(&[m.get("pubKey")]).unwrap_or_default();
        let tag_name = first_non_empty_str(&[m.get("tagName")]).unwrap_or_default();
        let aes_key = first_non_empty_str(&[m.get("aesKey")]).unwrap_or_default();
        out.push(SocketServerEntry {
            host_name,
            host_port,
            key,
            pub_key,
            tag_name,
            aes_key,
        });
    }
    out
}

const AUTH_ERROR_MESSAGES: &[(i32, &str)] = &[
    (102, "Phiên làm việc đã hết hạn, vui lòng đăng nhập lại."),
    (2002, "Mã xác minh không đúng. Vui lòng kiểm tra và thử lại."),
    (2003, "Mã xác minh hoặc phiên đã hết hạn. Vui lòng thử lại."),
    (2012, "Máy chủ yêu cầu xác minh bằng mã OTP để tiếp tục đăng nhập."),
    (2021, "Máy chủ yêu cầu gửi tin nhắn kích hoạt để nhận mã xác minh."),
    (2034, "Máy chủ yêu cầu xác minh tài khoản trước khi đăng nhập."),
    (2036, "Tài khoản yêu cầu trả lời câu hỏi bảo mật trên ứng dụng gốc."),
    (2037, "Máy chủ yêu cầu xác minh mã OTP trước khi đăng nhập."),
    (2046, "Máy chủ báo mật khẩu tài khoản đã bị đặt lại — đặt mật khẩu mới trong app điện thoại (Cá nhân → Tài khoản và bảo mật → Mật khẩu) rồi đăng nhập lại"),
    (2048, "Máy chủ yêu cầu xác minh bảo mật trực tiếp trên ứng dụng gốc trước khi đăng nhập."),
    (2052, "Đã vượt quá số lần nhận mã xác minh trong ngày. Vui lòng thử lại sau."),
    (2060, "Máy chủ yêu cầu xác minh Captcha trước khi đăng nhập. Vui lòng thử lại sau."),
];

fn localized_auth_error(code: Option<i32>, raw_message: Option<&str>) -> Option<String> {
    if let Some(c) = code {
        if let Some(&(_, msg)) = AUTH_ERROR_MESSAGES.iter().find(|&&(k, _)| k == c) {
            return Some(msg.to_owned());
        }
    }
    let trimmed = raw_message.unwrap_or("").trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("successful")
        || trimmed.eq_ignore_ascii_case("successful.")
    {
        return None;
    }
    Some(match code {
        Some(c) => format!("{trimmed} (mã {c})"),
        None => trimmed.to_owned(),
    })
}

/// Danh sách tên miền gốc hợp lệ cho URL QR đăng nhập (`/qr/l?tk=...`).
pub const QR_LOGIN_URL_HOSTS: &[&str] = &["zaloapp.com", "zalo.me"];

/// Kết quả phân tích chuỗi đầu vào QR đăng nhập PC/Web.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedQrLogin {
    ZToken(String),
    UrlToken { url: String, tk: String },
    DirectToken(String),
}

/// Kiểm tra định dạng chuỗi QR đăng nhập PC/Web theo mẫu `^Z\d+@[...]+$`.
pub fn is_valid_qr_login_ztoken(raw: &str) -> bool {
    let Some(rest) = raw.strip_prefix('Z') else {
        return false;
    };
    let Some(at_pos) = rest.find('@') else {
        return false;
    };
    if at_pos == 0 {
        return false;
    }
    let (digits, after_at) = rest.split_at(at_pos);
    let token_part = &after_at[1..];
    digits.bytes().all(|b| b.is_ascii_digit())
        && !token_part.is_empty()
        && token_part
            .bytes()
            .all(|b| matches!(b, b'!'..=b'~') && b != b'\'' && b != b'-')
}

/// Kiểm tra token QR sau bước giải mã (không rỗng, tối đa `QR_TOKEN_MAX_LEN`, chỉ ký tự ASCII in được không khoảng trắng).
pub fn is_valid_qr_token(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= QR_TOKEN_MAX_LEN
        && raw.bytes().all(|b| matches!(b, b'!'..=b'~'))
}

/// Phân tích URL QR đăng nhập dạng `http(s)://<host>/qr/l?tk=<mã>` và trả về `tk` nếu hợp lệ.
pub fn parse_qr_login_url(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.len() > QR_LOGIN_MAX_LEN || raw.chars().any(char::is_whitespace) {
        return None;
    }
    let (scheme, rest) = raw.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let authority_end = rest.find(|c| matches!(c, '/' | '?' | '#')).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty()
        || authority.contains('@')
        || authority.contains(':')
        || authority.contains('\\')
    {
        return None;
    }
    let url = reqwest::Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    if host.starts_with('.') || host.ends_with('.') || host.contains("..") {
        return None;
    }
    if !QR_LOGIN_URL_HOSTS
        .iter()
        .any(|base| host == *base || host.ends_with(&format!(".{base}")))
    {
        return None;
    }
    if !matches!(url.path(), "/qr/l" | "/qr/l/") {
        return None;
    }
    let tk = url
        .query_pairs()
        .find(|(k, _)| k == "tk")
        .map(|(_, v)| v.into_owned())?;
    if !is_valid_qr_token(&tk) {
        return None;
    }
    Some(tk)
}

fn validate_qr_token_arg(raw_token: &str) -> Result<(), QrLoginError> {
    if raw_token.is_empty() {
        return Err(QrLoginError::InvalidArgument("qr_token_khong_duoc_rong"));
    }
    if raw_token.len() > QR_TOKEN_MAX_LEN {
        return Err(QrLoginError::InvalidArgument("qr_token_qua_dai"));
    }
    if raw_token.trim().is_empty() {
        return Err(QrLoginError::InvalidArgument("qr_token_khong_duoc_rong"));
    }
    if !is_valid_qr_token(raw_token) {
        return Err(QrLoginError::InvalidArgument("qr_token_khong_hop_le"));
    }
    Ok(())
}

/// Phân tích chuỗi QR đăng nhập PC/Web (dạng `Z<số>@<mã>` hoặc URL `/qr/l?tk=<mã>`).
pub fn parse_pcweb_qr(raw_qr: &str) -> Result<ParsedQrLogin, QrLoginError> {
    if raw_qr.is_empty() {
        return Err(QrLoginError::InvalidArgument("qr_khong_duoc_rong"));
    }
    if raw_qr.len() > QR_LOGIN_MAX_LEN {
        return Err(QrLoginError::InvalidArgument("qr_qua_dai"));
    }
    if raw_qr.trim().is_empty() {
        return Err(QrLoginError::InvalidArgument("qr_khong_duoc_rong"));
    }
    if is_valid_qr_login_ztoken(raw_qr) {
        return Ok(ParsedQrLogin::ZToken(raw_qr.to_owned()));
    }
    if let Some(tk) = parse_qr_login_url(raw_qr) {
        return Ok(ParsedQrLogin::UrlToken {
            url: raw_qr.to_owned(),
            tk,
        });
    }
    Err(QrLoginError::InvalidArgument("qr_khong_dung_dinh_dang"))
}

/// Phân tích đầu vào giải mã QR đăng nhập PC/Web từ `qr` và/hoặc `tk`.
pub fn parse_pcweb_qr_input(
    raw_qr: Option<&str>,
    raw_tk: Option<&str>,
) -> Result<ParsedQrLogin, QrLoginError> {
    match (raw_qr, raw_tk) {
        (Some(qr), None) => parse_pcweb_qr(qr),
        (None, Some(tk)) => {
            validate_qr_token_arg(tk)?;
            Ok(ParsedQrLogin::DirectToken(tk.to_owned()))
        }
        (Some(qr), Some(tk)) => {
            let parsed = parse_pcweb_qr(qr)?;
            validate_qr_token_arg(tk)?;
            match parsed {
                ParsedQrLogin::UrlToken { url, tk: url_tk } if url_tk == tk => {
                    Ok(ParsedQrLogin::UrlToken { url, tk: url_tk })
                }
                _ => Err(QrLoginError::InvalidArgument("qr_token_khong_hop_le")),
            }
        }
        (None, None) => Err(QrLoginError::InvalidArgument("qr_khong_duoc_rong")),
    }
}

/// Giải mã đầu vào QR đăng nhập PC/Web (`qr` và/hoặc `tk`) bằng phiên điện thoại.
pub fn decode_pcweb_qr_input(
    raw_qr: Option<&str>,
    raw_tk: Option<&str>,
) -> Result<DecodedQrLogin, QrLoginError> {
    match parse_pcweb_qr_input(raw_qr, raw_tk)? {
        ParsedQrLogin::ZToken(_) => {
            Err(QrLoginError::Unsupported("chua_ho_tro_giai_ma_qr_dang_nhap"))
        }
        ParsedQrLogin::UrlToken { .. } | ParsedQrLogin::DirectToken(_) => Err(
            QrLoginError::Unsupported("chua_ho_tro_tra_cuu_thiet_bi_qr_dang_nhap"),
        ),
    }
}

/// Giải mã chuỗi QR đăng nhập PC/Web bằng phiên điện thoại.
pub fn decode_pcweb_qr(raw_qr: &str) -> Result<DecodedQrLogin, QrLoginError> {
    decode_pcweb_qr_input(Some(raw_qr), None)
}

/// Xác nhận hoặc từ chối yêu cầu đăng nhập PC/Web bằng `qr_token` trên phiên điện thoại.
pub fn confirm_pcweb_qr(
    raw_token: &str,
    _dong_y: bool,
) -> Result<QrLoginConfirmResult, QrLoginError> {
    validate_qr_token_arg(raw_token)?;
    Err(QrLoginError::Unsupported("chua_ho_tro_xac_nhan_qr_dang_nhap"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use axum::{Json, Router, extract::State, routing::post};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn two_fa_mock_contract_query_methods_selection_and_tokens() {
        use axum::{routing::get, response::Html};
        let calls = Arc::new(Mutex::new(Vec::<String>::new()));
        let app = Router::new()
            .route("/2fa", get(|uri: axum::http::Uri| async move {
                assert_eq!(uri.query(), Some("session=A%2BB&lang=vi&x=a+b"));
                Html("<button method='37' class='x' id='btn_email'><span>Email</span> của bạn</button><div id=btn_manual_otp method=91>Gọi tổng đài</div><button id='btn_zotp'>ZOTP</button>")
            }))
            .route("/otp-input", get(|| async { Html("<script>delegateActionToNativeApp(result.error_code, result.data);</script>") }))
            .route("/api/v1/2fa/methods", post({ let calls = calls.clone(); move |uri: axum::http::Uri, headers: axum::http::HeaderMap, body: String| {
                let calls = calls.clone(); async move {
                    assert_eq!(uri.query(), Some("session=A%2BB&lang=vi&x=a+b"));
                    assert_eq!(headers.get("content-type").unwrap(), "application/json");
                    let v: Value = serde_json::from_str(&body).unwrap();
                    calls.lock().unwrap().push(body);
                    Json(match v["method"].as_i64().unwrap() {
                        37 => json!({"error_code": 0}),
                        102 => json!({"error_code": 102}),
                        _ => json!({"error_code": 33})
                    })
                }
            }}))
            .route("/api/v1/2fa/verify", post(|uri: axum::http::Uri, body: String| async move {
                assert_eq!(uri.query(), Some("session=A%2BB&lang=vi&x=a+b"));
                let v: Value = serde_json::from_str(&body).unwrap();
                assert_eq!(v["method"], 37);
                Json(match v["code"].as_str().unwrap() {
                    "123456" => json!({"error_code": 0, "result": {"data": {"verifyToken": "MOCK_TOKEN"}}}),
                    "unknown" => json!({"error_code": 0, "result": {"data": {"unknown": "SECRET"}}}),
                    _ => json!({"error_code": 45, "error_message": "Sai mã"})
                })
            }));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
        let client = MobileLoginClient::with_hosts("http://127.0.0.1:1", "http://127.0.0.1:1", None).unwrap();
        let mut ch = PendingLoginChallenge::new_secure("phone".into(), &format!("http://{addr}/2fa?session=A%2BB&lang=vi&x=a+b"), None, (crate::auth::now() * 1000.0) as i64);
        let methods = client.fetch_2fa_methods(&ch).await.unwrap();
        assert_eq!(methods.iter().map(|m| m.method).collect::<Vec<_>>(), vec![37, 91]);
        assert_eq!(methods[0].label, "Email của bạn");
        client.select_2fa_method(&ch, 37).await.unwrap();
        assert!(matches!(client.select_2fa_method(&ch, 102).await.unwrap_err(), MobileError::SessionExpired { code: 102, .. }));
        assert!(client.select_2fa_method(&ch, 9).await.unwrap_err().to_string().contains("Phương thức hiện không còn khả dụng"));
        assert!(client.verify_2fa_code(&mut ch, 37, "bad").await.unwrap_err().to_string().contains("Sai mã (45)"));
        assert!(client.verify_2fa_code(&mut ch, 37, "unknown").await.unwrap_err().to_string().contains("chưa có token"));
        assert!(ch.verified_token.is_none());
        client.verify_2fa_code(&mut ch, 37, "123456").await.unwrap();
        assert_eq!(ch.verified_token.as_deref(), Some("MOCK_TOKEN"));
        assert_eq!(calls.lock().unwrap().len(), 3);
        task.abort();
    }

    #[test]
    fn two_fa_token_and_shape_do_not_invent_or_expose_values() {
        for key in TWO_FA_TOKEN_KEYS {
            let mut map = serde_json::Map::new();
            map.insert(key.into(), json!("SECRET"));
            let data = Value::Object(map);
            assert_eq!(two_fa_token(&data, 0).as_deref(), Some("SECRET"));
            assert!(!two_fa_shape(&data, 0).contains("SECRET"));
        }
        assert!(two_fa_token(&json!({"ticket": "SECRET"}), 0).is_none());
        assert!(two_fa_token(&json!("SECRET"), 0).is_none());
    }

    #[derive(Default)]
    struct MockAuthState {
        mode: String,
        calls: Vec<String>,
        zcid: String,
        bodies: Vec<(String, String)>,
        headers: Vec<(String, String)>,
    }

    fn encrypt_response_data(val: &Value, zcid: &str) -> String {
        encrypt_zcid_params(val, zcid).unwrap()
    }

    async fn spawn_mock_auth(mode: &str, zcid: String) -> (String, Arc<Mutex<MockAuthState>>, tokio::task::JoinHandle<()>) {
        let state = Arc::new(Mutex::new(MockAuthState {
            mode: mode.to_owned(),
            calls: Vec::new(),
            zcid,
            bodies: Vec::new(),
            headers: Vec::new(),
        }));

        async fn handler(
            State(st): State<Arc<Mutex<MockAuthState>>>,
            uri: axum::http::Uri,
            headers: axum::http::HeaderMap,
            body: String,
        ) -> Json<Value> {
            let path = uri.path().to_owned();
            let ua = headers
                .get(axum::http::header::USER_AGENT)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_owned();
            let (mode, zcid) = {
                let mut g = st.lock().unwrap();
                g.calls.push(format!("{path}:{body_len}", body_len = body.len()));
                g.bodies.push((path.clone(), body.clone()));
                g.headers.push((path.clone(), ua));
                (g.mode.clone(), g.zcid.clone())
            };

            match path.as_str() {
                "/sdk/mobile/ios" => Json(json!({"error_code": 0, "data": {"sdkId": "sdk_mock_1"}})),
                "/id/mobile/ios" => Json(json!({"error_code": 0, "data": {"deviceId": "2001.MOCK.DEV.1", "expire": 4_102_444_800_i64}})),
                "/api/register/verifyClientInfo" => {
                    if mode == "precheck_2048" {
                        return Json(json!({
                            "error_code": 2048,
                            "data": encrypt_response_data(&json!({"secureUrl": "https://verify.zalo.me/check"}), &zcid)
                        }));
                    }
                    Json(json!({
                        "error_code": 0,
                        "data": encrypt_response_data(&json!({"session_token": "zk000.mock_precheck_tok"}), &zcid)
                    }))
                }
                "/api/register/activePasswordWithQuestion" => {
                    if mode == "otp" {
                        return Json(json!({
                            "error_code": 2012,
                            "error_message": "OTP required",
                            "data": encrypt_response_data(&json!({"verify_methods": ["sms"], "pwd_token": "pwd_tok_1"}), &zcid)
                        }));
                    }
                    if mode == "fallback_2003" {
                        return Json(json!({"error_code": 2003, "error_message": "stale"}));
                    }
                    // Direct login returning access token without CryptKey so doLogin hydrates it
                    Json(json!({
                        "error_code": 0,
                        "data": encrypt_response_data(&json!({
                            "user_id": 100_000_101_i64,
                            "session_key": "p-5E.100000101.a1.MOCK_SK",
                            "token": "tok_needs_dologin"
                        }), &zcid)
                    }))
                }
                "/api/register/activeAccountByPassword" => Json(json!({
                    "error_code": 0,
                    "data": encrypt_response_data(&json!({
                        "user_id": 100_000_101_i64,
                        "session_key": "p-5E.100000101.a1.FALLBACK_SK",
                        "CrypKey": STANDARD.encode([0x22_u8; 16]),
                        "token": "tok_full",
                        "keySet": {"keySetId": "ks_16_chars_live", "keySetValue": STANDARD.encode([0x55_u8; 32])},
                        "socketServers": [{"hostName": "49.213.95.89", "hostPort": 443, "key": 5, "pubKey": "BR0HdKuunrwPLa0LE3hZo1JuticL3JhpuC8p+mNdLjE="}]
                    }), &zcid)
                })),
                "/api/register/getActivationCode" => Json(json!({
                    "error_code": 0,
                    "data": encrypt_response_data(&json!({
                        "activation_token": "act_tok_mock_1",
                        "activation_type": 1,
                        "activationNumber": 6
                    }), &zcid)
                })),
                "/api/register/activeAccountByActivationCode" => Json(json!({
                    "error_code": 0,
                    "data": encrypt_response_data(&json!({
                        "verificationToken": "verif_tok_mock_1",
                        "pwd_token": "pwd_tok_1"
                    }), &zcid)
                })),
                "/api/register/verifyAccount" => Json(json!({
                    "error_code": 0,
                    "data": encrypt_response_data(&json!({
                        "user_id": 100_000_101_i64,
                        "session_key": "p-5E.100000101.a1.OTP_SK",
                        "token": "tok_after_otp"
                    }), &zcid)
                })),
                "/api/login/doLogin" => Json(json!({
                    "error_code": 0,
                    "data": encrypt_response_data(&json!({
                        "user_id": 100_000_101_i64,
                        "session_key": "p-5E.100000101.a1.HYDRATED_SK",
                        "CrypKey": STANDARD.encode([0x44_u8; 16]),
                        "token": "tok_hydrated",
                        "send2me_id": 204_278_670_i64,
                        "zpw_service_map_v3": {
                            "chat": ["https://s1-wpa.chat.zalo.me"],
                            "profile": ["https://profile.api.zaloapp.com"],
                            "friend": "https://friend.talk.zing.vn"
                        },
                        "keySet": {
                            "keySetId": "m8Qp2Vx9Lz4Rn7Tw",
                            "keySetValue": STANDARD.encode([0x77_u8; 32]),
                            "aesPublicId": 111_i64,
                            "aesPrivateId": 222_i64
                        },
                        "socketServers": [{
                            "hostName": "49.213.95.89",
                            "hostPort": 443,
                            "key": 5,
                            "pubKey": "BR0HdKuunrwPLa0LE3hZo1JuticL3JhpuC8p+mNdLjE="
                        }]
                    }), &zcid)
                })),
                _ => Json(json!({"error_code": -1, "error_message": "unknown path"})),
            }
        }

        let app = Router::new()
            .route("/sdk/mobile/ios", post(handler))
            .route("/id/mobile/ios", post(handler))
            .route("/api/register/verifyClientInfo", post(handler))
            .route("/api/register/activePasswordWithQuestion", post(handler))
            .route("/api/register/activeAccountByPassword", post(handler))
            .route("/api/register/getActivationCode", post(handler))
            .route("/api/register/activeAccountByActivationCode", post(handler))
            .route("/api/register/verifyAccount", post(handler))
            .route("/api/login/doLogin", post(handler))
            .with_state(state.clone());

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (format!("http://{addr}"), state, task)
    }

    #[test]
    fn secure_challenge_keeps_origin_and_rejects_invalid_origins() {
        let ch = PendingLoginChallenge::new_secure("phone".into(),
            "https://zm-verification-center.zaloapp.com:9443/verify/v3/seq?session=A%2BB", None, 0);
        assert_eq!(ch.secure_origin.as_deref(), Some("https://zm-verification-center.zaloapp.com:9443"));
        assert_eq!(ch.secure_session.as_deref(), Some("A+B"));
        for raw in ["http://example.com/a", "https://user:pass@example.com/a", "javascript:alert(1)", "/relative"] {
            assert!(verification_origin(raw).is_err(), "{raw}");
        }
        let mut old = serde_json::to_value(&ch).unwrap();
        old.as_object_mut().unwrap().remove("secure_origin");
        let old: PendingLoginChallenge = serde_json::from_value(old).unwrap();
        let client = MobileLoginClient::with_hosts("http://unused", "http://unused", None).unwrap();
        assert!(client.for_challenge(&old).is_err());
    }

    #[tokio::test]
    async fn verify_requests_follow_each_challenge_origin_without_register_precheck() {
        use axum::{Router, Json, routing::post};
        use tokio::net::TcpListener;
        let app = Router::new().route("/verify/v3/api/check-session", post(|| async { Json(json!({})) }))
            .route("/verify/v3/api/qr/get-qr-info", post(|| async { Json(json!({
                "token": "MOCK", "qr_image": "data:image/png;base64,AAAA", "remain_secs": 60
            })) }));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
        let mut ch = PendingLoginChallenge::new_secure("phone".into(),
            &format!("http://{addr}/verify/v3/seq?session=S1"), None, (crate::auth::now() * 1000.0) as i64);
        let client = MobileLoginClient::with_hosts("http://127.0.0.1:1", "http://127.0.0.1:1", None).unwrap();
        let bound = client.for_challenge(&ch).unwrap();
        assert_eq!(bound.start_verify_qr("S1", false, None).await.unwrap().token, "MOCK");
        assert!(client.start_verify_qr("S1", false, None).await.is_err());
        let mut dev = MobileDeviceIdentity::generate_new().unwrap();
        // Phiên 2048 không còn bị chặn trước: nhập mã khi chưa có activation_token ⇒ Zalo-style Rejected 2003, không panic.
        assert!(matches!(client.verify_otp(&mut dev, &mut ch, "123456").await.unwrap(), LoginOutcome::Rejected { error_code: Some(2003), .. }));
        ch.error_code = None;
        ch.secure_session = None;
        ch.secure_origin = None;
        assert!(matches!(client.request_otp(&mut dev, &mut ch, "email").await.unwrap_err(), MobileError::InvalidArgument(_)));
        task.abort();
    }

    #[tokio::test]
    async fn poll_verify_result_waits_then_returns_token_on_scanned() {
        // Máy chủ giả cho luồng verify/v3: generate→token, get-verify-result WAITING rồi SCANNED.
        let calls = Arc::new(Mutex::new(0u32));

        async fn check_h() -> Json<Value> {
            Json(json!({ "error_code": 0 }))
        }
        async fn gen_h() -> Json<Value> {
            Json(json!({ "token": "QRTOKEN" }))
        }
        async fn result_h(State(c): State<Arc<Mutex<u32>>>) -> Json<Value> {
            let n = {
                let mut g = c.lock().unwrap();
                *g += 1;
                *g
            };
            if n >= 2 {
                Json(json!({ "status": 1, "verifyToken": "VTOKEN_OK" }))
            } else {
                Json(json!({ "status": 0 }))
            }
        }

        let app = Router::new()
            .route("/verify/v3/api/check-session", post(check_h))
            .route("/verify/v3/api/qr/generate", post(gen_h))
            .route("/verify/v3/api/qr/get-verify-result", post(result_h))
            .with_state(calls.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let _task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = MobileLoginClient::with_hosts("http://unused", "http://unused", None)
            .unwrap()
            .with_verify_host(format!("http://{addr}"));
        let token = client.poll_verify_result("SESS_ABC", None).await.unwrap();
        assert_eq!(token, "VTOKEN_OK");
        assert!(*calls.lock().unwrap() >= 2, "phải poll ít nhất 2 lần (WAITING rồi SCANNED)");
    }

    #[tokio::test]
    async fn poll_verify_result_errors_on_rejected() {
        async fn gen_h() -> Json<Value> {
            Json(json!({ "token": "QRTOKEN" }))
        }
        async fn result_rejected() -> Json<Value> {
            Json(json!({ "status": 2 }))
        }
        let app = Router::new()
            .route("/verify/v3/api/check-session", post(|| async { Json(json!({})) }))
            .route("/verify/v3/api/qr/generate", post(gen_h))
            .route("/verify/v3/api/qr/get-verify-result", post(result_rejected));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let _task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = MobileLoginClient::with_hosts("http://unused", "http://unused", None)
            .unwrap()
            .with_verify_host(format!("http://{addr}"));
        let err = client.poll_verify_result("S", None).await.unwrap_err();
        assert!(matches!(err, MobileError::Server { .. }), "từ chối phải trả MobileError::Server");
    }

    #[test]
    fn extract_url_query_parses_session() {
        assert_eq!(
            extract_url_query("https://accounts.zalo.me/verify/v3/seq?session=ABC123&x=1", "session").as_deref(),
            Some("ABC123")
        );
        assert_eq!(extract_url_query("https://x/verify?a=1", "session"), None);
    }

    #[test]
    fn phone_normalization_accepts_vn_formats() {
        assert_eq!(normalize_vn_phone("0912345678").unwrap(), "+84912345678");
        assert_eq!(normalize_vn_phone("84 912-345-678").unwrap(), "+84912345678");
        assert_eq!(normalize_vn_phone("+84912345678").unwrap(), "+84912345678");
        assert!(normalize_vn_phone("12345").is_err());
    }

    #[tokio::test]
    async fn password_login_hydrates_dologin_and_filters_forbidden_hosts() {
        let mut dev = MobileDeviceIdentity::generate_new().unwrap();
        let (base, state, task) = spawn_mock_auth("direct", dev.zcid.clone()).await;
        let client = MobileLoginClient::with_hosts(&base, &base, None).unwrap();

        let (outcome, chal) = client
            .login_password(&mut dev, "0912345678", "secret_pw", None)
            .await
            .unwrap();
        assert!(chal.is_none());
        let LoginOutcome::Authenticated { session } = outcome else {
            panic!("expected Authenticated, got {outcome:?}");
        };
        assert_eq!(session.uid, 100_000_101);
        assert_eq!(session.session_key, "p-5E.100000101.a1.HYDRATED_SK");
        assert_eq!(session.crypt_key, vec![0x44_u8; 16]);
        assert!(session.has_valid_key_set());
        assert!(!session.service_hosts.contains_key("chat"));
        assert_eq!(
            session.service_hosts.get("friend").map(String::as_str),
            Some(DEFAULT_FRIEND_HOST)
        );
        assert_eq!(dev.device_identifier.as_deref(), Some("2001.MOCK.DEV.1"));
        assert!(state.lock().unwrap().calls.iter().any(|c| c.starts_with("/api/login/doLogin:")));
        task.abort();
    }

    fn form_pairs(body: &str) -> BTreeMap<String, String> {
        reqwest::Url::parse(&format!("http://x/?{body}"))
            .unwrap()
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect()
    }

    struct CapturedLoginPackets {
        precheck: Value,
        password: Value,
        id_data: Value,
        sdk_form: BTreeMap<String, String>,
        user_agents: BTreeMap<String, String>,
        raw_bodies: BTreeMap<String, String>,
    }

    /// Gói đăng nhập gửi tới máy chủ giả: payload giải mã của register, form ZDK, User-Agent và raw bodies.
    async fn capture_login_packets(dev: &mut MobileDeviceIdentity) -> CapturedLoginPackets {
        let (base, state, task) = spawn_mock_auth("direct", dev.zcid.clone()).await;
        let client = MobileLoginClient::with_hosts(&base, &base, None).unwrap();
        let (outcome, _) = client
            .login_password(dev, "0912345678", "secret_pw", None)
            .await
            .unwrap();
        assert!(matches!(outcome, LoginOutcome::Authenticated { .. }), "{outcome:?}");
        let (bodies, hdrs) = {
            let g = state.lock().unwrap();
            (g.bodies.clone(), g.headers.clone())
        };
        task.abort();
        let body_of = |path: &str| bodies.iter().find(|(p, _)| p == path).map(|(_, b)| b.clone()).unwrap();
        let inner_of = |path: &str| {
            let pairs = form_pairs(&body_of(path));
            decrypt_zcid_params(&pairs["data"], &dev.zcid).unwrap()
        };
        let precheck = inner_of("/api/register/verifyClientInfo");
        let password = inner_of("/api/register/activePasswordWithQuestion");
        let id_form = form_pairs(&body_of("/id/mobile/ios"));
        let id_data: Value = serde_json::from_str(&id_form["data"]).unwrap();
        let sdk_form = form_pairs(&body_of("/sdk/mobile/ios"));
        let user_agents: BTreeMap<String, String> = hdrs.into_iter().collect();
        let raw_bodies: BTreeMap<String, String> = bodies.into_iter().collect();
        CapturedLoginPackets {
            precheck,
            password,
            id_data,
            sdk_form,
            user_agents,
            raw_bodies,
        }
    }

    #[tokio::test]
    async fn ipad_profile_login_packets_match_source_and_iphone_is_unchanged() {
        // iPad: model/zcid/UA/dev_type theo ZolaLogin.swift:329-330,1029-1038 + ZolaCrypto.swift:440-447.
        let mut ipad = MobileDeviceIdentity::generate_new().unwrap();
        assert!(ipad.apply_profile(crate::mobile::session::DeviceProfile::Ipad, 1_700_000_000_000).unwrap());
        let ipad_pkt = capture_login_packets(&mut ipad).await;
        assert_eq!(
            ipad_pkt.user_agents.get("/sdk/mobile/ios").map(String::as_str),
            Some("Zalo/261002 (iPad; iOS 26.3.1; Scale/2.00)")
        );
        assert_eq!(
            ipad_pkt.user_agents.get("/id/mobile/ios").map(String::as_str),
            Some("Zalo/261002 (iPad; iOS 26.3.1; Scale/2.00)")
        );
        assert_eq!(
            ipad_pkt.user_agents.get("/api/register/verifyClientInfo").map(String::as_str),
            Some("vng.com.vn.zalo.useragent")
        );
        assert_eq!(
            ipad_pkt.user_agents.get("/api/register/activePasswordWithQuestion").map(String::as_str),
            Some("vng.com.vn.zalo.useragent")
        );
        for inner in [&ipad_pkt.precheck, &ipad_pkt.password] {
            assert_eq!(inner["client_type"], 2);
            assert_eq!(inner["type"], 2);
            assert_eq!(inner["client_version"], 261_002_802_i64);
            assert_eq!(inner["model"], "iPadPro_@26.3.1_@NJ");
            assert_eq!(inner["device_name"], "iPad Pro");
            assert_eq!(inner["width"], 834);
            assert_eq!(inner["height"], 1210);
            assert_eq!(inner["zcid"], ipad.zcid.as_str());
        }
        assert_eq!(ipad_pkt.id_data["dev_type"], "tablet");
        assert_eq!(ipad_pkt.id_data["mod"], "iPad16,3");
        assert_eq!(ipad_pkt.id_data["dpi"], "2.00");
        assert_eq!(ipad_pkt.id_data["ss"], "834x1210");
        assert_eq!(ipad_pkt.sdk_form["model"], "iPad16,3");
        assert_eq!(ipad_pkt.sdk_form["screenSize"], "834x1210");
        assert_eq!(extract_zcid_identity(&ipad.zcid), (ipad.idfa.clone(), "iPadPro_@26.3.1_@NJ".to_owned()));
        assert_eq!(user_agent_for_platform(&ipad.short_model(), &ipad.os_version()), "Zalo/261002 (iPad; iOS 26.3.1; Scale/2.00)");

        // iPhone (mặc định): gói giữ nguyên từng byte như trước khi có hồ sơ.
        let mut phone_default = MobileDeviceIdentity::generate_new().unwrap();
        let mut phone_explicit = phone_default.clone();
        assert!(!phone_explicit.apply_profile(crate::mobile::session::DeviceProfile::Iphone, 1).unwrap());
        assert_eq!(phone_explicit, phone_default);
        let def_pkt = capture_login_packets(&mut phone_default).await;
        let exp_pkt = capture_login_packets(&mut phone_explicit).await;
        assert_eq!(
            exp_pkt.raw_bodies["/sdk/mobile/ios"],
            def_pkt.raw_bodies["/sdk/mobile/ios"]
        );
        assert_eq!(exp_pkt.id_data, def_pkt.id_data);
        assert_eq!(def_pkt.id_data["dev_type"], "mobile");
        assert_eq!(def_pkt.id_data["mod"], "iPhone17,1");
        assert_eq!(def_pkt.id_data["dpi"], "3.00");
        assert_eq!(def_pkt.id_data["ss"], "402x874");
        assert_eq!(def_pkt.sdk_form["model"], "iPhone17,1");
        assert_eq!(def_pkt.sdk_form["screenSize"], "402x874");
        for pkt in [&def_pkt, &exp_pkt] {
            assert_eq!(
                pkt.user_agents.get("/sdk/mobile/ios").map(String::as_str),
                Some("Zalo/261002 (iPhone; iOS 26.3.1; Scale/3.00)")
            );
            assert_eq!(
                pkt.user_agents.get("/id/mobile/ios").map(String::as_str),
                Some("Zalo/261002 (iPhone; iOS 26.3.1; Scale/3.00)")
            );
            assert_eq!(
                pkt.user_agents.get("/api/register/verifyClientInfo").map(String::as_str),
                Some("vng.com.vn.zalo.useragent")
            );
            assert_eq!(
                pkt.user_agents.get("/api/register/activePasswordWithQuestion").map(String::as_str),
                Some("vng.com.vn.zalo.useragent")
            );
            for inner in [&pkt.precheck, &pkt.password] {
                assert_eq!(inner["client_type"], 2);
                assert_eq!(inner["type"], 2);
                assert_eq!(inner["client_version"], 261_002_802_i64);
                assert_eq!(inner["model"], "iP16Pro_@26.3.1_@NJ");
                assert_eq!(inner["device_name"], "iPhone 16 Pro");
                assert_eq!(inner["width"], 402);
                assert_eq!(inner["height"], 874);
                assert_eq!(inner["zcid"], phone_default.zcid.as_str());
            }
        }
    }

    #[tokio::test]
    async fn precheck_2048_returns_secure_verification_url() {
        let mut dev = MobileDeviceIdentity::generate_new().unwrap();
        let (base, _state, task) = spawn_mock_auth("precheck_2048", dev.zcid.clone()).await;
        let client = MobileLoginClient::with_hosts(&base, &base, None).unwrap();

        let (outcome, _) = client
            .login_password(&mut dev, "0912345678", "secret_pw", None)
            .await
            .unwrap();
        match outcome {
            LoginOutcome::SecureVerification { secure_url, error_code } => {
                assert_eq!(error_code, 2048);
                assert_eq!(secure_url, "https://verify.zalo.me/check");
            }
            other => panic!("expected SecureVerification, got {other:?}"),
        }
        task.abort();
    }

    #[tokio::test]
    async fn otp_challenge_request_and_verify_hydrates_session() {
        let mut dev = MobileDeviceIdentity::generate_new().unwrap();
        let (base, _state, task) = spawn_mock_auth("otp", dev.zcid.clone()).await;
        let client = MobileLoginClient::with_hosts(&base, &base, None).unwrap();

        let (outcome, chal) = client
            .login_password(&mut dev, "0912345678", "secret_pw", None)
            .await
            .unwrap();
        assert!(matches!(outcome, LoginOutcome::OtpRequired { error_code: Some(2012), .. }));
        let mut challenge = chal.expect("challenge must be returned");

        let info = client
            .request_otp(&mut dev, &mut challenge, "callOrSms")
            .await
            .unwrap();
        assert!(info.sent);
        assert_eq!(info.otp_length, 6);

        let verified = client.verify_otp(&mut dev, &mut challenge, "123456").await.unwrap();
        match verified {
            LoginOutcome::Authenticated { session } => {
                assert_eq!(session.uid, 100_000_101);
                assert!(session.has_valid_key_set());
            }
            other => panic!("expected Authenticated after OTP, got {other:?}"),
        }
        task.abort();
    }

    #[tokio::test]
    async fn ensure_device_identifier_fresh_and_cached_sdk_retry() {
        #[derive(Default)]
        struct MockZdkState {
            fail_next_id: bool,
            sdk_seq: usize,
            sdk_calls: Vec<String>,
            id_calls: Vec<String>,
        }

        async fn zdk_handler(
            State(st): State<Arc<Mutex<MockZdkState>>>,
            uri: axum::http::Uri,
            body: String,
        ) -> Json<Value> {
            let mut g = st.lock().unwrap();
            match uri.path() {
                "/sdk/mobile/ios" => {
                    g.sdk_calls.push(body);
                    g.sdk_seq += 1;
                    Json(json!({
                        "error_code": 0,
                        "data": { "sdkId": format!("sdk_mock_{}", g.sdk_seq) }
                    }))
                }
                "/id/mobile/ios" => {
                    g.id_calls.push(body);
                    if g.fail_next_id {
                        g.fail_next_id = false;
                        return Json(json!({
                            "error_code": -1,
                            "error_message": "stale sdkId"
                        }));
                    }
                    let seq = g.id_calls.len();
                    Json(json!({
                        "error_code": 0,
                        "data": {
                            "deviceId": format!("2001.MOCK.DEV.{seq}"),
                            "expire": 4_102_444_800_i64
                        }
                    }))
                }
                _ => Json(json!({"error_code": -1})),
            }
        }

        let state = Arc::new(Mutex::new(MockZdkState::default()));
        let app = Router::new()
            .route("/sdk/mobile/ios", post(zdk_handler))
            .route("/id/mobile/ios", post(zdk_handler))
            .with_state(Arc::clone(&state));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = MobileLoginClient::with_hosts(&base, &base, None).unwrap();
        let mut dev = MobileDeviceIdentity::generate_new().unwrap();
        dev.zdk_sdk_id = None;
        dev.device_identifier = None;
        dev.device_identifier_expires_at_ms = None;

        // Fresh registration + mint
        let dev_id_fresh = client.ensure_device_identifier(&mut dev).await.unwrap();
        assert_eq!(dev_id_fresh, "2001.MOCK.DEV.1");
        assert_eq!(dev.zdk_sdk_id.as_deref(), Some("sdk_mock_1"));
        assert_eq!(dev.device_identifier.as_deref(), Some("2001.MOCK.DEV.1"));

        // Cached-SDK invalidation retry: first /id/mobile/ios fails -> re-registers -> second mint succeeds
        state.lock().unwrap().fail_next_id = true;
        dev.zdk_sdk_id = Some("stale_sdk_cached".to_owned());
        dev.device_identifier = None;
        dev.device_identifier_expires_at_ms = None;

        let dev_id_retry = client.ensure_device_identifier(&mut dev).await.unwrap();
        assert_eq!(dev_id_retry, "2001.MOCK.DEV.3");
        assert_eq!(dev.zdk_sdk_id.as_deref(), Some("sdk_mock_2"));
        assert_eq!(dev.device_identifier.as_deref(), Some("2001.MOCK.DEV.3"));

        let g = state.lock().unwrap();
        assert_eq!(g.sdk_calls.len(), 2);
        assert_eq!(g.id_calls.len(), 3);
        assert!(g.id_calls[1].contains("sdkId=stale_sdk_cached"));
        assert!(g.id_calls[2].contains("sdkId=sdk_mock_2"));
        drop(g);
        task.abort();
    }

    #[test]
    fn parse_login_response_preserves_raw_16_char_crypt_key_and_decodes_b64() {
        let dev = MobileDeviceIdentity::generate_new().unwrap();
        let client = MobileLoginClient::with_hosts("http://127.0.0.1:1", "http://127.0.0.1:1", None).unwrap();

        // 16-char raw CrypKey that is also valid Base64 (decodes to 12 bytes) must be kept as 16 raw bytes.
        let raw_obj = json!({
            "error_code": 0,
            "data": {
                "user_id": 100_000_101_i64,
                "session_key": "p-5E.100000101.a1.RAW_CK",
                "CrypKey": "0123456789ABCDEF"
            }
        });
        let (outcome_raw, chal_raw) =
            client.parse_login_response(&dev, "+84912345678", Some(&raw_obj), "", None);
        assert!(chal_raw.is_none());
        let LoginOutcome::Authenticated { session: session_raw } = outcome_raw else {
            panic!("expected Authenticated, got {outcome_raw:?}");
        };
        assert_eq!(session_raw.crypt_key, b"0123456789ABCDEF");

        // 24-char Base64-encoded 16-byte CrypKey must still decode to the expected 16 raw bytes.
        let expected_b64_bytes = [0xAB_u8; 16];
        let b64_obj = json!({
            "error_code": 0,
            "data": {
                "user_id": 100_000_101_i64,
                "session_key": "p-5E.100000101.a1.B64_CK",
                "CrypKey": STANDARD.encode(expected_b64_bytes)
            }
        });
        let (outcome_b64, chal_b64) =
            client.parse_login_response(&dev, "+84912345678", Some(&b64_obj), "", None);
        assert!(chal_b64.is_none());
        let LoginOutcome::Authenticated { session: session_b64 } = outcome_b64 else {
            panic!("expected Authenticated, got {outcome_b64:?}");
        };
        assert_eq!(session_b64.crypt_key, expected_b64_bytes);
    }

    #[tokio::test]
    async fn complete_secure_login_uses_saved_qr_token_without_calling_generate() {
        let mut dev = MobileDeviceIdentity::generate_new().unwrap();
        dev.device_identifier = Some("2001.MOCK.DEV.1".into());
        dev.device_identifier_expires_at_ms = Some(4_102_444_800_000);
        let zcid = dev.zcid.clone();

        #[derive(Default)]
        struct VerifySpy {
            generate_calls: u32,
            last_result_body: String,
        }
        let spy = Arc::new(Mutex::new(VerifySpy::default()));

        async fn gen_h(State(s): State<Arc<Mutex<VerifySpy>>>) -> Json<Value> {
            s.lock().unwrap().generate_calls += 1;
            Json(json!({ "token": "SHOULD_NOT_BE_CALLED" }))
        }
        async fn result_h(State(s): State<Arc<Mutex<VerifySpy>>>, body: String) -> Json<Value> {
            s.lock().unwrap().last_result_body = body;
            Json(json!({ "status": 1, "verifyToken": "VT_FROM_SAVED" }))
        }
        async fn verify_account_h(State(zcid): State<String>) -> Json<Value> {
            Json(json!({
                "error_code": 0,
                "data": encrypt_response_data(&json!({
                    "user_id": 100_000_101_i64,
                    "session_key": "p-5E.100000101.a1.SEC_SK",
                    "CrypKey": STANDARD.encode([0x33_u8; 16]),
                    "token": "tok_sec",
                    "keySet": {
                        "keySetId": "ks_16_chars_live",
                        "keySetValue": STANDARD.encode([0x55_u8; 32]),
                    },
                    "socketServers": [{
                        "hostName": "49.213.95.89",
                        "hostPort": 443,
                        "key": 5,
                        "pubKey": "BR0HdKuunrwPLa0LE3hZo1JuticL3JhpuC8p+mNdLjE=",
                    }]
                }), &zcid)
            }))
        }

        let verify_app = Router::new()
            .route("/verify/v3/api/qr/generate", post(gen_h))
            .route("/verify/v3/api/qr/get-verify-result", post(result_h))
            .with_state(Arc::clone(&spy));
        let v_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let v_addr = v_listener.local_addr().unwrap();
        let v_task = tokio::spawn(async move {
            axum::serve(v_listener, verify_app).await.unwrap();
        });

        let reg_app = Router::new()
            .route("/api/register/verifyAccount", post(verify_account_h))
            .with_state(zcid);
        let r_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let r_addr = r_listener.local_addr().unwrap();
        let r_task = tokio::spawn(async move {
            axum::serve(r_listener, reg_app).await.unwrap();
        });

        let reg_base = format!("http://{r_addr}");
        let client = MobileLoginClient::with_hosts(&reg_base, &reg_base, None)
            .unwrap()
            .with_verify_host(format!("http://{v_addr}"));
        let mut challenge = PendingLoginChallenge::new_secure(
            "+84912345678".into(),
            "https://accounts.zalo.me/verify/v3/seq?session=SESS_SAVED",
            Some("PWD_TOK".into()),
            1_700_000_000_000,
        );
        challenge.verify_qr_token = Some("SAVED_QR_TOK".into());

        let outcome = client
            .complete_secure_login(&mut dev, "0912345678", "secret_pw", &challenge)
            .await
            .unwrap();
        assert!(matches!(outcome, LoginOutcome::Authenticated { .. }));
        let guard = spy.lock().unwrap();
        assert_eq!(guard.generate_calls, 0);
        assert!(guard.last_result_body.contains("t=SAVED_QR_TOK"));

        v_task.abort();
        r_task.abort();
    }

    #[tokio::test]
    async fn complete_secure_with_token_falls_back_to_h1_h2_when_verify_account_rejects() {
        let mut dev = MobileDeviceIdentity::generate_new().unwrap();
        dev.device_identifier = Some("2001.MOCK.DEV.1".into());
        dev.device_identifier_expires_at_ms = Some(4_102_444_800_000);
        let zcid = dev.zcid.clone();

        #[derive(Default)]
        struct FallbackState {
            zcid: String,
            calls: Vec<String>,
        }
        let st = Arc::new(Mutex::new(FallbackState {
            zcid,
            calls: Vec::new(),
        }));

        async fn handler(
            State(st): State<Arc<Mutex<FallbackState>>>,
            uri: axum::http::Uri,
        ) -> Json<Value> {
            let path = uri.path().to_owned();
            let zcid = {
                let mut g = st.lock().unwrap();
                g.calls.push(path.clone());
                g.zcid.clone()
            };
            match path.as_str() {
                "/api/register/verifyAccount" => Json(json!({
                    "error_code": -1,
                    "error_message": "verifyAccount rejected",
                })),
                "/api/register/verifyClientInfo" => Json(json!({
                    "error_code": 2048,
                    "data": encrypt_response_data(&json!({"secureUrl": "https://verify.zalo.me/check?session=S2"}), &zcid)
                })),
                "/api/register/activePasswordWithQuestion" => Json(json!({
                    "error_code": 0,
                    "data": encrypt_response_data(&json!({
                        "user_id": 100_000_101_i64,
                        "session_key": "p-5E.100000101.a1.H2_SK",
                        "CrypKey": STANDARD.encode([0x44_u8; 16]),
                        "token": "tok_h2",
                        "keySet": {
                            "keySetId": "ks_16_chars_live",
                            "keySetValue": STANDARD.encode([0x55_u8; 32]),
                        },
                        "socketServers": [{
                            "hostName": "49.213.95.89",
                            "hostPort": 443,
                            "key": 5,
                            "pubKey": "BR0HdKuunrwPLa0LE3hZo1JuticL3JhpuC8p+mNdLjE=",
                        }]
                    }), &zcid)
                })),
                _ => Json(json!({"error_code": -1})),
            }
        }

        let app = Router::new()
            .route("/api/register/verifyAccount", post(handler))
            .route("/api/register/verifyClientInfo", post(handler))
            .route("/api/register/activePasswordWithQuestion", post(handler))
            .with_state(Arc::clone(&st));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let base = format!("http://{addr}");
        let client = MobileLoginClient::with_hosts(&base, &base, None).unwrap();
        let outcome = client
            .complete_secure_with_token(&mut dev, "0912345678", "secret_pw", Some("PWD_TOK"), "VT_H2")
            .await
            .unwrap();
        let LoginOutcome::Authenticated { session } = outcome else {
            panic!("expected Authenticated from H2 fallback, got {outcome:?}");
        };
        assert_eq!(session.session_key, "p-5E.100000101.a1.H2_SK");
        let calls = st.lock().unwrap().calls.clone();
        assert_eq!(
            calls,
            vec![
                "/api/register/verifyAccount",
                "/api/register/verifyClientInfo",
                "/api/register/activePasswordWithQuestion",
            ]
        );
        task.abort();
    }

    #[tokio::test]
    async fn start_verify_qr_blocks_unsafe_qr_image_and_reuses_get_qr_info() {
        #[derive(Default)]
        struct QrMockState {
            unsafe_mode: bool,
            generate_calls: u32,
        }
        let st = Arc::new(Mutex::new(QrMockState {
            unsafe_mode: true,
            generate_calls: 0,
        }));

        async fn check_h() -> Json<Value> {
            Json(json!({ "error_code": 0 }))
        }
        async fn info_h(State(st): State<Arc<Mutex<QrMockState>>>) -> Json<Value> {
            if st.lock().unwrap().unsafe_mode {
                Json(json!({
                    "token": "T_UNSAFE",
                    "qr_image": "data:image/svg+xml;base64,PHN2Zz4=",
                    "remain_secs": 90
                }))
            } else {
                Json(json!({
                    "token": "T_INFO",
                    "qr_image": "data:image/png;base64,iVBORw0KGgo=",
                    "remain_secs": 85
                }))
            }
        }
        async fn gen_h(State(st): State<Arc<Mutex<QrMockState>>>) -> Json<Value> {
            st.lock().unwrap().generate_calls += 1;
            Json(json!({
                "token": "T_GEN",
                "qr_image": "https://qr.zalo.me/gen.png",
                "remain_secs": 120
            }))
        }

        let app = Router::new()
            .route("/verify/v3/api/check-session", post(check_h))
            .route("/verify/v3/api/qr/get-qr-info", post(info_h))
            .route("/verify/v3/api/qr/generate", post(gen_h))
            .with_state(Arc::clone(&st));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = MobileLoginClient::with_hosts("http://unused", "http://unused", None)
            .unwrap()
            .with_verify_host(format!("http://{addr}"));

        let err = client.start_verify_qr("S1", false, None).await.unwrap_err();
        assert!(matches!(err, MobileError::Server { .. }));
        assert_eq!(st.lock().unwrap().generate_calls, 0);

        st.lock().unwrap().unsafe_mode = false;
        let qr = client.start_verify_qr("S1", false, None).await.unwrap();
        assert_eq!(qr.token, "T_INFO");
        assert_eq!(qr.qr_image, "data:image/png;base64,iVBORw0KGgo=");
        assert_eq!(qr.remain_secs, 85);
        assert_eq!(st.lock().unwrap().generate_calls, 0);

        task.abort();
    }

    #[test]
    fn pending_challenge_deserializes_legacy_json_without_verify_qr_token() {
        let legacy = json!({
            "phone": "+84912345678",
            "fields": ["verificationToken"],
            "session_token": null,
            "verification_token": null,
            "pwd_token": "pwd_1",
            "activation_token": null,
            "activation_type": null,
            "method": null,
            "is_forgot_password": false,
            "error_code": 2048,
            "error_message": null,
            "otp_length": 6,
            "sms_gateway": null,
            "sms_content_hint": null,
            "sms_format": null,
            "timeout_seconds": null,
            "title": null,
            "created_at_ms": 1_700_000_000_000_i64
        })
        .to_string();

        let parsed: PendingLoginChallenge = serde_json::from_str(&legacy).unwrap();
        assert_eq!(parsed.phone, "+84912345678");
        assert_eq!(parsed.pwd_token.as_deref(), Some("pwd_1"));
        assert!(parsed.secure_session.is_none());
        assert!(parsed.verify_qr_token.is_none());
        assert!(parsed.verified_token.is_none());
        assert!(parsed.seq_question_type.is_none());
        assert!(parsed.seq_choices.is_empty());
    }

    #[tokio::test]
    async fn seq_question_sanitizes_thumb_and_seq_answer_sends_repeated_keys() {
        let captured_answer_body = Arc::new(Mutex::new(String::new()));

        async fn check_h() -> Json<Value> {
            Json(json!({ "error_code": 0 }))
        }
        async fn question_h() -> Json<Value> {
            Json(json!({
                "error_code": 0,
                "question_type": "friend",
                "choices": [
                    { "value": "111", "title": "An", "thumb": "https://s120-ava-talk.zadn.vn/an.jpg" },
                    { "value": "222", "title": "Binh", "thumb": "javascript:alert(1)" },
                    { "value": "333", "title": "Chi", "thumb": "http://insecure.example/c.png" },
                    { "value": "444", "title": "Dung", "thumb": "data:image/png;base64,abc" }
                ]
            }))
        }
        async fn answer_h(
            State(captured): State<Arc<Mutex<String>>>,
            body: String,
        ) -> Json<Value> {
            *captured.lock().unwrap() = body;
            Json(json!({
                "error_code": 0,
                "access_token": "SEQ_ACCESS_TOK"
            }))
        }

        let app = Router::new()
            .route("/verify/v3/api/check-session", post(check_h))
            .route("/verify/v3/api/seq/get-question", post(question_h))
            .route("/verify/v3/api/seq/answer", post(answer_h))
            .with_state(Arc::clone(&captured_answer_body));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = MobileLoginClient::with_hosts("http://unused", "http://unused", None)
            .unwrap()
            .with_verify_host(format!("http://{addr}"));

        let q = client.fetch_verify_question("S_SEQ").await.unwrap();
        let VerifyQuestionResult::Question {
            question_type,
            choices,
        } = q
        else {
            panic!("expected Question, got {q:?}");
        };
        assert_eq!(question_type, "friend");
        assert_eq!(choices.len(), 4);
        assert_eq!(
            choices[0].thumb.as_deref(),
            Some("https://s120-ava-talk.zadn.vn/an.jpg")
        );
        assert!(choices[1].thumb.is_none());
        assert!(choices[2].thumb.is_none());
        assert!(choices[3].thumb.is_none());

        let ans = client
            .submit_verify_answer(
                "S_SEQ",
                "friend",
                &["111".into(), "222".into(), "333".into()],
            )
            .await
            .unwrap();
        assert_eq!(
            ans,
            VerifyAnswerResult::Verified {
                access_token: "SEQ_ACCESS_TOK".into()
            }
        );
        let body = captured_answer_body.lock().unwrap().clone();
        assert!(
            body.contains("answers=111&answers=222&answers=333"),
            "unexpected seq/answer body: {body}"
        );

        task.abort();
    }

    #[test]
    fn localized_auth_error_maps_2046_and_known_codes_to_vietnamese() {
        let expected_2046 = "Máy chủ báo mật khẩu tài khoản đã bị đặt lại — đặt mật khẩu mới trong app điện thoại (Cá nhân → Tài khoản và bảo mật → Mật khẩu) rồi đăng nhập lại";
        assert_eq!(
            localized_auth_error(Some(2046), Some("Password is reset")).as_deref(),
            Some(expected_2046)
        );

        let dev = MobileDeviceIdentity::generate_new().unwrap();
        let client = MobileLoginClient::with_hosts("http://127.0.0.1:1", "http://127.0.0.1:1", None).unwrap();
        let obj_2046 = json!({
            "error_code": 2046,
            "error_message": "Password is reset"
        });
        let (outcome, chal) = client.parse_login_response(&dev, "+84912345678", Some(&obj_2046), "", None);
        assert!(chal.is_none());
        match outcome {
            LoginOutcome::Rejected { error_code, error_message } => {
                assert_eq!(error_code, Some(2046));
                assert_eq!(error_message, expected_2046);
            }
            other => panic!("expected Rejected 2046, got {other:?}"),
        }

        for code in [2002, 2003, 2012, 2021, 2034, 2036, 2037, 2048, 2052, 2060] {
            let mapped = localized_auth_error(Some(code), Some("OTP required / Limit exceeded")).unwrap();
            assert!(!mapped.contains("OTP required"), "code {code} leaked English: {mapped}");
            assert!(!mapped.contains("Limit exceeded"), "code {code} leaked English: {mapped}");
        }

        let obj_2012 = json!({
            "error_code": 2012,
            "error_message": "OTP required",
            "data": { "verify_methods": ["sms"] }
        });
        let (otp_outcome, otp_chal) = client.parse_login_response(&dev, "+84912345678", Some(&obj_2012), "", None);
        match otp_outcome {
            LoginOutcome::OtpRequired { error_code, error_message, .. } => {
                assert_eq!(error_code, Some(2012));
                assert_eq!(
                    error_message.as_deref(),
                    localized_auth_error(Some(2012), None).as_deref()
                );
            }
            other => panic!("expected OtpRequired 2012, got {other:?}"),
        }
        assert_eq!(
            otp_chal.unwrap().error_message.as_deref(),
            localized_auth_error(Some(2012), None).as_deref()
        );

        assert_eq!(
            localized_auth_error(Some(2999), Some("Some raw")).as_deref(),
            Some("Some raw (mã 2999)")
        );
    }

    #[test]
    fn parse_login_response_extracts_upload_config_and_multi_host_lists() {
        let dev = MobileDeviceIdentity::generate_new().unwrap();
        let client =
            MobileLoginClient::with_hosts("http://127.0.0.1:1", "http://127.0.0.1:1", None)
                .unwrap();
        let payload = json!({
            "error_code": 0,
            "data": {
                "user_id": 100_000_101_i64,
                "session_key": "p-5E.100000101.a1.SK_UP",
                "CrypKey": STANDARD.encode([0x44_u8; 16]),
                "zpw_service_map_v3": {
                    "photo_talk": [
                        "https://photo1.api.zaloapp.com",
                        "https://s1-wpa.chat.zalo.me",
                        "https://photo2.api.zaloapp.com/"
                    ],
                    "register_talk_m_s": [
                        "https://reg1.zaloapp.com",
                        "https://reg2.zaloapp.com"
                    ],
                    "friend": "https://friend.talk.zing.vn"
                },
                "settings": {
                    "uploadConfig": {
                        "api_url": "https://upcfg.zaloapp.com/api/v1/video/upload-config"
                    },
                    "domain_config": {
                        "group_api": ["https://group1.api.zaloapp.com", "https://group2.api.zaloapp.com"]
                    }
                }
            }
        });
        let (outcome, chal) =
            client.parse_login_response(&dev, "+84912345678", Some(&payload), "", None);
        assert!(chal.is_none());
        let LoginOutcome::Authenticated { session } = outcome else {
            panic!("expected Authenticated, got {outcome:?}");
        };
        assert_eq!(
            session.service_hosts.get("upload_config").map(String::as_str),
            Some("https://upcfg.zaloapp.com/api/v1/video/upload-config")
        );
        assert_eq!(
            session.service_host_lists.get("upload_config"),
            Some(&vec![
                "https://upcfg.zaloapp.com/api/v1/video/upload-config".to_owned()
            ])
        );
        assert_eq!(
            session.service_host_lists.get("photo_talk"),
            Some(&vec![
                "https://photo1.api.zaloapp.com".to_owned(),
                "https://photo2.api.zaloapp.com/".to_owned(),
            ])
        );
        assert_eq!(
            session.service_host_lists.get("register_talk_m_s"),
            Some(&vec![
                "https://reg1.zaloapp.com".to_owned(),
                "https://reg2.zaloapp.com".to_owned(),
            ])
        );
        assert_eq!(
            session.service_hosts.get("friend").map(String::as_str),
            Some(DEFAULT_FRIEND_HOST)
        );
        assert_eq!(
            session.service_host_lists.get("group_api"),
            Some(&vec![
                "https://group1.api.zaloapp.com".to_owned(),
                "https://group2.api.zaloapp.com".to_owned(),
            ])
        );

        let first_only = parse_service_hosts(payload["data"].get("zpw_service_map_v3"));
        assert_eq!(
            first_only.get("photo_talk").map(String::as_str),
            Some("https://photo1.api.zaloapp.com")
        );
    }
}
