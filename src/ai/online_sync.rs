//! Đồng bộ bất đồng bộ kho kiến thức online: crawl an toàn, tôn trọng robots.txt/sitemap, rate-limit và lập lịch hằng ngày.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::Read as _,
    sync::Arc,
};

use base64::Engine as _;
use flate2::read::GzDecoder;
use reqwest::{
    StatusCode, Url,
    header::{HeaderName, HeaderValue},
};
use tokio::time::{Duration, Instant, sleep, timeout};

use crate::{
    ai::{
        error_contains_blocked,
        kb::{
            self, Category, DocMeta, KbSourceKind, KbStore, MAX_ONLINE_DOC_BYTES,
            MAX_ONLINE_DOCS_PER_CATEGORY, MAX_ONLINE_TOTAL_BYTES, ONLINE_MAX_ERRORS_KEPT,
            OnlineCategoryState, OnlinePageCache, OnlineSyncError, OnlineSyncStatus,
        },
        online_convert::{
            ConvertOutcome, RobotsRules, SitemapKind, canonicalize_crawl_url,
            convert_by_content_type_with_title, normalize_content_type, parse_robots_txt,
            parse_sitemap_xml, rewrite_public_doc_url, same_origin, url_to_doc_id,
            url_to_filename,
        },
    },
    auth,
    backup::{local_ymd_hms, valid_hhmm},
    net_guard,
};

pub const ONLINE_MAX_PAGES: usize = 1000;
pub const ONLINE_RATE_LIMIT_MS: u64 = 500;
pub const ONLINE_PAGE_TIMEOUT_S: u64 = 20;
pub const ONLINE_MAX_PAGE_BYTES: usize = 5 * 1024 * 1024;
pub const ONLINE_MAX_ROBOTS_BYTES: usize = 512 * 1024;
pub const ONLINE_MAX_SITEMAP_BYTES: usize = 5 * 1024 * 1024;
pub const ONLINE_MAX_CHILD_SITEMAPS: usize = 50;
pub const ONLINE_MAX_REDIRECTS: usize = 5;
pub const ONLINE_DEFAULT_REFRESH_TIME: &str = "03:00";
pub const ONLINE_DEFAULT_TZ_OFFSET_MIN: i32 = 420;
pub const ONLINE_RETRY_MAX_ROUNDS: usize = 2;
pub const ONLINE_RETRY_DELAY_S: u64 = 30;
pub const ONLINE_RETRY_MAX_DELAY_S: u64 = 120;
pub const ONLINE_RETRY_MAX_TOTAL_S: u64 = 600;

const ONLINE_USER_AGENT: &str = "RaloKB/1.0";

#[derive(Debug, Clone)]
pub struct OnlineSyncOptions {
    pub allow_private: bool,
    pub min_interval_ms: u64,
    pub page_timeout_s: u64,
    pub max_pages: usize,
    pub max_page_bytes: usize,
    pub scheduled_date: Option<String>,
    pub retry_max_rounds: usize,
    pub retry_delay_ms: u64,
    pub retry_max_delay_ms: u64,
    pub retry_max_total_ms: u64,
}

impl OnlineSyncOptions {
    pub fn production() -> Self {
        Self {
            allow_private: false,
            min_interval_ms: ONLINE_RATE_LIMIT_MS,
            page_timeout_s: ONLINE_PAGE_TIMEOUT_S,
            max_pages: ONLINE_MAX_PAGES,
            max_page_bytes: ONLINE_MAX_PAGE_BYTES,
            scheduled_date: None,
            retry_max_rounds: ONLINE_RETRY_MAX_ROUNDS,
            retry_delay_ms: ONLINE_RETRY_DELAY_S * 1_000_u64,
            retry_max_delay_ms: ONLINE_RETRY_MAX_DELAY_S * 1_000_u64,
            retry_max_total_ms: ONLINE_RETRY_MAX_TOTAL_S * 1_000_u64,
        }
    }

    #[cfg(test)]
    pub fn for_local_test() -> Self {
        Self {
            allow_private: true,
            min_interval_ms: 0_u64,
            page_timeout_s: 10_u64,
            max_pages: ONLINE_MAX_PAGES,
            max_page_bytes: ONLINE_MAX_PAGE_BYTES,
            scheduled_date: None,
            retry_max_rounds: ONLINE_RETRY_MAX_ROUNDS,
            retry_delay_ms: 0_u64,
            retry_max_delay_ms: 1_000_u64,
            retry_max_total_ms: 5_000_u64,
        }
    }
}

struct RateLimiter {
    min_interval: Duration,
    last_request: Option<Instant>,
}

impl RateLimiter {
    fn new(min_interval_ms: u64) -> Self {
        Self {
            min_interval: Duration::from_millis(min_interval_ms),
            last_request: None,
        }
    }

    async fn wait(&mut self) {
        if !self.min_interval.is_zero()
            && let Some(prev) = self.last_request
        {
            let elapsed = prev.elapsed();
            if elapsed < self.min_interval {
                sleep(self.min_interval - elapsed).await;
            }
        }
        self.last_request = Some(Instant::now());
    }
}

#[derive(Debug, Clone)]
struct FetchedResponse {
    content_type: Option<String>,
    etag: Option<String>,
    last_modified: Option<String>,
    final_url: Url,
    body: Vec<u8>,
}

#[derive(Debug, Clone)]
enum FetchOutcome {
    Ok(FetchedResponse),
    NotModified,
}

#[derive(Debug, Clone)]
struct FetchError {
    code: &'static str,
    message: String,
    permanent_not_found: bool,
    retryable: bool,
    retry_after_s: Option<u64>,
}

impl FetchError {
    fn transient(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            permanent_not_found: false,
            retryable: true,
            retry_after_s: None,
        }
    }

    fn transient_with_retry_after(
        code: &'static str,
        message: impl Into<String>,
        retry_after_s: Option<u64>,
    ) -> Self {
        Self {
            code,
            message: message.into(),
            permanent_not_found: false,
            retryable: true,
            retry_after_s,
        }
    }

    fn permanent(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            permanent_not_found: false,
            retryable: false,
            retry_after_s: None,
        }
    }

    fn not_found(status: u16) -> Self {
        Self {
            code: "http_khong_tim_thay",
            message: format!("HTTP {status}"),
            permanent_not_found: true,
            retryable: false,
            retry_after_s: None,
        }
    }
}

pub(crate) fn is_retryable_http_status(status_code: u16) -> bool {
    matches!(status_code, 408_u16 | 429_u16) || (500_u16..=599_u16).contains(&status_code)
}

pub(crate) fn parse_retry_after_value(raw: &str, now_epoch_secs: u64) -> Option<u64> {
    let trimmed = raw.trim();
    if let Ok(secs) = trimmed.parse::<u64>() {
        return Some(secs);
    }

    let (_, rest) = trimmed.split_once(',')?;
    let parts: Vec<&str> = rest.split_whitespace().collect();
    if parts.len() != 5_usize {
        return None;
    }
    if !(parts[4].eq_ignore_ascii_case("GMT") || parts[4].eq_ignore_ascii_case("UTC")) {
        return None;
    }

    let day = parts[0].parse::<u32>().ok()?;
    if !(1_u32..=31_u32).contains(&day) {
        return None;
    }
    let month: u32 = match parts[1].to_ascii_lowercase().as_str() {
        "jan" => 1_u32,
        "feb" => 2_u32,
        "mar" => 3_u32,
        "apr" => 4_u32,
        "may" => 5_u32,
        "jun" => 6_u32,
        "jul" => 7_u32,
        "aug" => 8_u32,
        "sep" => 9_u32,
        "oct" => 10_u32,
        "nov" => 11_u32,
        "dec" => 12_u32,
        _ => return None,
    };
    let year = parts[2].parse::<i64>().ok()?;
    if !(1970_i64..=9999_i64).contains(&year) {
        return None;
    }

    let mut hms = parts[3].split(':');
    let hh = hms.next()?.parse::<u32>().ok()?;
    let mm = hms.next()?.parse::<u32>().ok()?;
    let ss = hms.next()?.parse::<u32>().ok()?;
    if hms.next().is_some() || hh >= 24_u32 || mm >= 60_u32 || ss > 60_u32 {
        return None;
    }
    let ss_clamped = ss.min(59_u32);

    let y = if month <= 2_u32 {
        year - 1_i64
    } else {
        year
    };
    let era = if y >= 0_i64 { y } else { y - 399_i64 } / 400_i64;
    let yoe = (y - era * 400_i64) as u64;
    let m_adj = if month > 2_u32 {
        month - 3_u32
    } else {
        month + 9_u32
    } as u64;
    let doy = (153_u64 * m_adj + 2_u64) / 5_u64 + (day as u64) - 1_u64;
    let doe = yoe * 365_u64 + yoe / 4_u64 - yoe / 100_u64 + doy;
    let days = era * 146_097_i64 + (doe as i64) - 719_468_i64;

    let epoch = days * 86_400_i64
        + (hh as i64) * 3_600_i64
        + (mm as i64) * 60_i64
        + (ss_clamped as i64);
    if epoch <= 0_i64 {
        Some(0_u64)
    } else {
        Some((epoch as u64).saturating_sub(now_epoch_secs))
    }
}

fn parse_retry_after_secs(
    headers: &reqwest::header::HeaderMap,
    now_epoch_secs: u64,
) -> Option<u64> {
    let raw = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?;
    parse_retry_after_value(raw, now_epoch_secs)
}

pub(crate) fn compute_round_retry_wait_ms<I: IntoIterator<Item = Option<u64>>>(
    retry_after_secs: I,
    default_delay_ms: u64,
    max_delay_ms: u64,
) -> u64 {
    retry_after_secs
        .into_iter()
        .map(|ra| {
            ra.map_or(default_delay_ms, |s| s.saturating_mul(1_000_u64))
                .min(max_delay_ms)
        })
        .max()
        .unwrap_or(0_u64)
}

struct FetchAuth<'a> {
    root_url: &'a Url,
    auth_type: &'a str,
    auth_header: &'a str,
    secret: Option<&'a str>,
}

fn should_send_auth(cur_url: &Url, root_url: &Url) -> bool {
    same_origin(cur_url, root_url)
}

fn attach_auth_headers(
    mut req: reqwest::RequestBuilder,
    cur_url: &Url,
    auth: &FetchAuth<'_>,
) -> reqwest::RequestBuilder {
    if !should_send_auth(cur_url, auth.root_url) {
        return req;
    }
    let Some(secret) = auth.secret.map(str::trim).filter(|s| !s.is_empty()) else {
        return req;
    };
    match auth.auth_type {
        "bearer" => {
            if let Ok(val) = HeaderValue::from_str(&format!("Bearer {secret}")) {
                req = req.header(reqwest::header::AUTHORIZATION, val);
            }
        }
        "header" => {
            let hdr = auth.auth_header.trim();
            if !hdr.is_empty()
                && let Ok(name) = HeaderName::from_bytes(hdr.as_bytes())
                && let Ok(val) = HeaderValue::from_str(secret)
            {
                req = req.header(name, val);
            }
        }
        "basic" => {
            let encoded = if secret.contains(':') {
                base64::engine::general_purpose::STANDARD.encode(secret.as_bytes())
            } else {
                secret.to_owned()
            };
            if let Ok(val) = HeaderValue::from_str(&format!("Basic {encoded}")) {
                req = req.header(reqwest::header::AUTHORIZATION, val);
            }
        }
        _ => {}
    }
    req
}

fn is_redirect_status(status: StatusCode) -> bool {
    matches!(
        status.as_u16(),
        301_u16 | 302_u16 | 303_u16 | 307_u16 | 308_u16
    )
}

fn header_trimmed(headers: &reqwest::header::HeaderMap, name: reqwest::header::HeaderName) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn is_gzip_encoded(headers: &reqwest::header::HeaderMap) -> bool {
    headers
        .get(reqwest::header::CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|enc| {
            enc.split(',')
                .any(|part| part.trim().eq_ignore_ascii_case("gzip"))
        })
}

fn decompress_gzip_capped(raw: &[u8], max_bytes: usize) -> Result<Vec<u8>, FetchError> {
    let limit = (max_bytes as u64).saturating_add(1_u64);
    let mut decoder = GzDecoder::new(raw).take(limit);
    let mut out = Vec::new();
    decoder
        .read_to_end(&mut out)
        .map_err(|_| FetchError::transient("ai_doc_than_loi", "Lỗi giải nén gzip"))?;
    if out.len() > max_bytes {
        return Err(FetchError::permanent(
            "ai_than_qua_lon",
            "Nội dung giải nén vượt giới hạn",
        ));
    }
    Ok(out)
}

async fn fetch_url_safe(
    url: &Url,
    ralo_port: u16,
    opts: &OnlineSyncOptions,
    auth: &FetchAuth<'_>,
    if_none_match: Option<&str>,
    if_modified_since: Option<&str>,
    max_bytes: usize,
) -> Result<FetchOutcome, FetchError> {
    let mut cur_url = net_guard::validate_online_url(url.as_str(), ralo_port, opts.allow_private)
        .map_err(|code| FetchError::permanent(code, code))?;

    for hop in 0_usize..=ONLINE_MAX_REDIRECTS {
        let client = net_guard::build_online_client(
            &cur_url,
            ralo_port,
            opts.allow_private,
            opts.page_timeout_s,
        )
        .map_err(|code| FetchError::permanent(code, code))?;

        let mut req = client
            .get(cur_url.clone())
            .header(reqwest::header::USER_AGENT, ONLINE_USER_AGENT)
            .header(reqwest::header::ACCEPT_ENCODING, "identity");
        req = attach_auth_headers(req, &cur_url, auth);

        if hop == 0_usize {
            if let Some(etag) = if_none_match.map(str::trim).filter(|s| !s.is_empty())
                && let Ok(val) = HeaderValue::from_str(etag)
            {
                req = req.header(reqwest::header::IF_NONE_MATCH, val);
            }
            if let Some(lm) = if_modified_since.map(str::trim).filter(|s| !s.is_empty())
                && let Ok(val) = HeaderValue::from_str(lm)
            {
                req = req.header(reqwest::header::IF_MODIFIED_SINCE, val);
            }
        }

        let resp = match req.send().await {
            Ok(r) => r,
            Err(e) => {
                if e.is_timeout() {
                    return Err(FetchError::transient("ai_het_gio", "ai_het_gio"));
                } else if error_contains_blocked(&e) {
                    return Err(FetchError::permanent("ai_dich_bi_chan", "ai_dich_bi_chan"));
                } else {
                    return Err(FetchError::transient("ai_ket_noi_loi", "ai_ket_noi_loi"));
                }
            }
        };

        let status = resp.status();
        let status_code = status.as_u16();

        if status == StatusCode::NOT_MODIFIED {
            return Ok(FetchOutcome::NotModified);
        }

        if is_redirect_status(status) {
            if hop >= ONLINE_MAX_REDIRECTS {
                return Err(FetchError::permanent(
                    "ai_chuyen_huong_bi_chan",
                    "Quá nhiều chuyển hướng",
                ));
            }
            let Some(loc) = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Err(FetchError::permanent(
                    "ai_chuyen_huong_bi_chan",
                    "Thiếu đích chuyển hướng",
                ));
            };
            let next_url = cur_url.join(loc).map_err(|_| {
                FetchError::permanent("ai_chuyen_huong_bi_chan", "URL chuyển hướng không hợp lệ")
            })?;
            cur_url = net_guard::validate_online_url(
                next_url.as_str(),
                ralo_port,
                opts.allow_private,
            )
            .map_err(|code| {
                let mapped = if code == "ai_dich_bi_chan" {
                    "ai_dich_bi_chan"
                } else {
                    "ai_chuyen_huong_bi_chan"
                };
                FetchError::permanent(mapped, mapped)
            })?;
            continue;
        }

        if status.is_redirection() {
            return Err(FetchError::permanent(
                "ai_chuyen_huong_bi_chan",
                format!("HTTP {status_code}"),
            ));
        }
        if status_code == 404_u16 || status_code == 410_u16 {
            return Err(FetchError::not_found(status_code));
        }
        if status_code == 401_u16 || status_code == 403_u16 {
            return Err(FetchError::permanent(
                "ai_xac_thuc_that_bai",
                format!("HTTP {status_code}"),
            ));
        }
        if !status.is_success() {
            if is_retryable_http_status(status_code) {
                let ra = parse_retry_after_secs(resp.headers(), now_secs());
                return Err(FetchError::transient_with_retry_after(
                    "http_loi",
                    format!("HTTP {status_code}"),
                    ra,
                ));
            }
            return Err(FetchError::permanent("http_loi", format!("HTTP {status_code}")));
        }

        let content_type = header_trimmed(resp.headers(), reqwest::header::CONTENT_TYPE);
        let etag = header_trimmed(resp.headers(), reqwest::header::ETAG);
        let last_modified = header_trimmed(resp.headers(), reqwest::header::LAST_MODIFIED);
        let gzip = is_gzip_encoded(resp.headers());

        let raw_body = net_guard::read_response_capped(resp, max_bytes)
            .await
            .map_err(|code| {
                if code == "ai_than_qua_lon" {
                    FetchError::permanent(code, code)
                } else {
                    FetchError::transient(code, code)
                }
            })?;
        let body = if gzip {
            decompress_gzip_capped(&raw_body, max_bytes)?
        } else {
            raw_body
        };

        return Ok(FetchOutcome::Ok(FetchedResponse {
            content_type,
            etag,
            last_modified,
            final_url: cur_url,
            body,
        }));
    }

    Err(FetchError::permanent(
        "ai_chuyen_huong_bi_chan",
        "Quá nhiều chuyển hướng",
    ))
}

async fn fetch_rate_limited(
    limiter: &mut RateLimiter,
    url: &Url,
    ralo_port: u16,
    opts: &OnlineSyncOptions,
    auth: &FetchAuth<'_>,
    if_none_match: Option<&str>,
    if_modified_since: Option<&str>,
    max_bytes: usize,
) -> Result<FetchOutcome, FetchError> {
    limiter.wait().await;
    fetch_url_safe(
        url,
        ralo_port,
        opts,
        auth,
        if_none_match,
        if_modified_since,
        max_bytes,
    )
    .await
}

enum BoundedFetchOutcome {
    Completed(Result<FetchOutcome, FetchError>),
    TimedOutBeforeFetch,
    TimedOutDuringFetch,
}

#[allow(clippy::too_many_arguments)]
async fn fetch_rate_limited_bounded(
    limiter: &mut RateLimiter,
    retry_started: Instant,
    retry_budget: Duration,
    url: &Url,
    ralo_port: u16,
    opts: &OnlineSyncOptions,
    auth: &FetchAuth<'_>,
    if_none_match: Option<&str>,
    if_modified_since: Option<&str>,
    max_bytes: usize,
) -> BoundedFetchOutcome {
    let Some(wait_remaining) = retry_budget
        .checked_sub(retry_started.elapsed())
        .filter(|d| !d.is_zero())
    else {
        return BoundedFetchOutcome::TimedOutBeforeFetch;
    };
    if timeout(wait_remaining, limiter.wait()).await.is_err() {
        return BoundedFetchOutcome::TimedOutBeforeFetch;
    }
    let Some(fetch_remaining) = retry_budget
        .checked_sub(retry_started.elapsed())
        .filter(|d| !d.is_zero())
    else {
        return BoundedFetchOutcome::TimedOutBeforeFetch;
    };
    match timeout(
        fetch_remaining,
        fetch_url_safe(
            url,
            ralo_port,
            opts,
            auth,
            if_none_match,
            if_modified_since,
            max_bytes,
        ),
    )
    .await
    {
        Ok(inner) => BoundedFetchOutcome::Completed(inner),
        Err(_) => BoundedFetchOutcome::TimedOutDuringFetch,
    }
}

fn origin_url(url: &Url) -> Option<Url> {
    let mut origin = url.clone();
    origin.set_path("/");
    origin.set_query(None);
    origin.set_fragment(None);
    Some(origin)
}

fn url_path_and_query(url: &Url) -> String {
    match url.query() {
        Some(q) => format!("{}?{}", url.path(), q),
        None => url.path().to_owned(),
    }
}

fn is_direct_non_html_mime(mime: &str) -> bool {
    matches!(
        mime,
        "text/plain"
            | "text/markdown"
            | "text/x-markdown"
            | "text/csv"
            | "application/csv"
            | "text/tab-separated-values"
            | "application/json"
            | "text/json"
            | "application/pdf"
    ) || mime.ends_with("+json")
}

fn now_secs() -> u64 {
    let raw = auth::now();
    if raw.is_finite() && raw >= 0.0_f64 {
        raw as u64
    } else {
        0_u64
    }
}

fn truncate_utf8_bytes(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while end > 0_usize && !text.is_char_boundary(end) {
        end -= 1_usize;
    }
    text[..end].to_owned()
}

fn push_recent_error(errors: &mut Vec<OnlineSyncError>, entry: OnlineSyncError) {
    errors.insert(0_usize, entry);
    errors.truncate(ONLINE_MAX_ERRORS_KEPT);
}

fn non_empty_opt(s: &str) -> Option<&str> {
    let t = s.trim();
    if t.is_empty() { None } else { Some(t) }
}

fn validate_crawl_candidate(
    candidate: &Url,
    root_url: &Url,
    robots: &RobotsRules,
    ralo_port: u16,
    allow_private: bool,
) -> bool {
    same_origin(root_url, candidate)
        && net_guard::validate_online_url(candidate.as_str(), ralo_port, allow_private).is_ok()
        && robots.is_allowed(&url_path_and_query(candidate))
}

fn collect_sitemap_urls(
    locs: Vec<String>,
    root_url: &Url,
    robots: &RobotsRules,
    ralo_port: u16,
    allow_private: bool,
    max_pages: usize,
    seen: &mut HashSet<String>,
    out: &mut Vec<Url>,
) {
    for raw_loc in locs {
        if out.len() >= max_pages {
            break;
        }
        let Ok(parsed) = Url::parse(raw_loc.trim()) else {
            continue;
        };
        if !validate_crawl_candidate(&parsed, root_url, robots, ralo_port, allow_private) {
            continue;
        }
        let canonical = canonicalize_crawl_url(&parsed);
        if seen.insert(canonical) {
            out.push(parsed);
        }
    }
}

async fn discover_sitemap_targets(
    limiter: &mut RateLimiter,
    root_url: &Url,
    robots: &RobotsRules,
    ralo_port: u16,
    opts: &OnlineSyncOptions,
    auth: &FetchAuth<'_>,
    max_pages: usize,
) -> Vec<Url> {
    let mut candidates: Vec<Url> = Vec::new();
    let mut seen_candidates: HashSet<String> = HashSet::new();

    for raw_sm in &robots.sitemaps {
        let Ok(sm_url) = Url::parse(raw_sm.trim()) else {
            continue;
        };
        if !same_origin(root_url, &sm_url) {
            continue;
        }
        if net_guard::validate_online_url(sm_url.as_str(), ralo_port, opts.allow_private).is_err() {
            continue;
        }
        let canon = canonicalize_crawl_url(&sm_url);
        if seen_candidates.insert(canon) {
            candidates.push(sm_url);
        }
    }

    let mut fetched_sitemaps: HashSet<String> = HashSet::new();
    let mut child_count: usize = 0_usize;
    let mut targets: Vec<Url> = Vec::new();
    let mut seen_targets: HashSet<String> = HashSet::new();

    for pass in 0_u8..2_u8 {
        let pass_candidates = if pass == 0_u8 {
            std::mem::take(&mut candidates)
        } else {
            if !targets.is_empty() || targets.len() >= max_pages {
                break;
            }
            let mut fallback: Vec<Url> = Vec::new();
            if let Some(origin) = origin_url(root_url)
                && let Ok(default_sm) = origin.join("sitemap.xml")
                && net_guard::validate_online_url(
                    default_sm.as_str(),
                    ralo_port,
                    opts.allow_private,
                )
                .is_ok()
            {
                let canon = canonicalize_crawl_url(&default_sm);
                if !fetched_sitemaps.contains(&canon) {
                    fallback.push(default_sm);
                }
            }
            fallback
        };

        for sm_url in pass_candidates {
            if targets.len() >= max_pages {
                break;
            }
            let sm_canon = canonicalize_crawl_url(&sm_url);
            if !fetched_sitemaps.insert(sm_canon) {
                continue;
            }
            let Ok(FetchOutcome::Ok(resp)) = fetch_rate_limited(
                limiter,
                &sm_url,
                ralo_port,
                opts,
                auth,
                None,
                None,
                ONLINE_MAX_SITEMAP_BYTES,
            )
            .await
            else {
                continue;
            };
            if resp.body.contains(&0_u8) {
                continue;
            }
            let xml = String::from_utf8_lossy(&resp.body);
            match parse_sitemap_xml(&xml) {
                SitemapKind::UrlSet(locs) => {
                    collect_sitemap_urls(
                        locs,
                        root_url,
                        robots,
                        ralo_port,
                        opts.allow_private,
                        max_pages,
                        &mut seen_targets,
                        &mut targets,
                    );
                }
                SitemapKind::SitemapIndex(child_locs) => {
                    for raw_child in child_locs {
                        if targets.len() >= max_pages
                            || child_count >= ONLINE_MAX_CHILD_SITEMAPS
                        {
                            break;
                        }
                        let Ok(child_url) = Url::parse(raw_child.trim()) else {
                            continue;
                        };
                        if !same_origin(root_url, &child_url)
                            || net_guard::validate_online_url(
                                child_url.as_str(),
                                ralo_port,
                                opts.allow_private,
                            )
                            .is_err()
                        {
                            continue;
                        }
                        let child_canon = canonicalize_crawl_url(&child_url);
                        if !fetched_sitemaps.insert(child_canon) {
                            continue;
                        }
                        child_count += 1_usize;
                        let Ok(FetchOutcome::Ok(child_resp)) = fetch_rate_limited(
                            limiter,
                            &child_url,
                            ralo_port,
                            opts,
                            auth,
                            None,
                            None,
                            ONLINE_MAX_SITEMAP_BYTES,
                        )
                        .await
                        else {
                            continue;
                        };
                        if child_resp.body.contains(&0_u8) {
                            continue;
                        }
                        let child_xml = String::from_utf8_lossy(&child_resp.body);
                        if let SitemapKind::UrlSet(locs) = parse_sitemap_xml(&child_xml) {
                            collect_sitemap_urls(
                                locs,
                                root_url,
                                robots,
                                ralo_port,
                                opts.allow_private,
                                max_pages,
                                &mut seen_targets,
                                &mut targets,
                            );
                        }
                    }
                }
            }
        }
    }

    targets
}

struct PendingRetry {
    target_url: Url,
    fetch_url: Url,
    canonical_url: String,
    doc_id: String,
    is_root: bool,
    attempts: u32,
    last_error: FetchError,
    reserved_bytes: usize,
}

struct SyncAccum<'a> {
    cat_id: &'a str,
    other_online_bytes: usize,
    next_docs: Vec<DocMeta>,
    updated_texts: HashMap<String, String>,
    next_pages: BTreeMap<String, OnlinePageCache>,
    unchanged_count: usize,
    error_count: usize,
    recent_errors: Vec<OnlineSyncError>,
    cat_bytes: usize,
    reserved_bytes: usize,
    hit_storage_limit: bool,
}

impl<'a> SyncAccum<'a> {
    fn new(cat_id: &'a str, other_online_bytes: usize, cap_docs: usize) -> Self {
        Self {
            cat_id,
            other_online_bytes,
            next_docs: Vec::with_capacity(cap_docs),
            updated_texts: HashMap::new(),
            next_pages: BTreeMap::new(),
            unchanged_count: 0_usize,
            error_count: 0_usize,
            recent_errors: Vec::new(),
            cat_bytes: 0_usize,
            reserved_bytes: 0_usize,
            hit_storage_limit: false,
        }
    }

    fn used_bytes(&self) -> usize {
        self.other_online_bytes
            .saturating_add(self.cat_bytes)
            .saturating_add(self.reserved_bytes)
    }

    fn reserve_prev_doc_bytes(&mut self, prev_doc: Option<&DocMeta>) -> usize {
        let Some(pd) = prev_doc else {
            return 0_usize;
        };
        if self.used_bytes().saturating_add(pd.size_bytes) <= MAX_ONLINE_TOTAL_BYTES {
            self.reserved_bytes = self.reserved_bytes.saturating_add(pd.size_bytes);
            pd.size_bytes
        } else {
            0_usize
        }
    }

    fn release_reserved_bytes(&mut self, bytes: usize) {
        self.reserved_bytes = self.reserved_bytes.saturating_sub(bytes);
    }

    fn record_error(
        &mut self,
        url: String,
        code: String,
        message: String,
        attempts: u32,
        kept_old_at: u64,
    ) {
        push_recent_error(
            &mut self.recent_errors,
            OnlineSyncError {
                url,
                code,
                message,
                at: now_secs(),
                attempts,
                kept_old_at,
            },
        );
        self.error_count += 1_usize;
    }

    fn keep_prev_doc_if_fits(
        &mut self,
        canonical_url: &str,
        prev_page: Option<&OnlinePageCache>,
        prev_doc: Option<&DocMeta>,
    ) -> u64 {
        let Some(pd) = prev_doc else {
            return 0_u64;
        };
        if self.used_bytes().saturating_add(pd.size_bytes) > MAX_ONLINE_TOTAL_BYTES {
            return 0_u64;
        }
        self.cat_bytes += pd.size_bytes;
        self.next_docs.push(pd.clone());
        if let Some(pp) = prev_page {
            self.next_pages
                .insert(canonical_url.to_owned(), pp.clone());
        }
        prev_page
            .map(|pp| pp.updated_at)
            .filter(|&ts| ts > 0_u64)
            .unwrap_or(pd.uploaded_at)
    }

    fn record_fetch_error(
        &mut self,
        canonical_url: String,
        fetch_err: FetchError,
        attempts: u32,
        prev_page: Option<&OnlinePageCache>,
        prev_doc: Option<&DocMeta>,
    ) {
        let kept_old_at = if !fetch_err.permanent_not_found {
            self.keep_prev_doc_if_fits(&canonical_url, prev_page, prev_doc)
        } else {
            0_u64
        };
        self.record_error(
            canonical_url,
            fetch_err.code.to_owned(),
            fetch_err.message,
            attempts,
            kept_old_at,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_success(
        &mut self,
        target_url: &Url,
        canonical_url: String,
        doc_id: String,
        is_root: bool,
        outcome: FetchOutcome,
        pre_converted: Option<(ConvertOutcome, String)>,
        prev_page: Option<&OnlinePageCache>,
        prev_doc: Option<&DocMeta>,
        attempts: u32,
    ) {
        match outcome {
            FetchOutcome::NotModified => {
                if let Some(pd) = prev_doc {
                    if self.used_bytes().saturating_add(pd.size_bytes) > MAX_ONLINE_TOTAL_BYTES {
                        self.record_error(
                            canonical_url,
                            "kho_du_lieu_day".to_owned(),
                            "Vượt giới hạn dung lượng kho online (32 MB)".to_owned(),
                            attempts,
                            0_u64,
                        );
                        self.hit_storage_limit = true;
                    } else {
                        self.cat_bytes += pd.size_bytes;
                        self.next_docs.push(pd.clone());
                        if let Some(pp) = prev_page {
                            self.next_pages.insert(canonical_url, pp.clone());
                        }
                        self.unchanged_count += 1_usize;
                    }
                }
            }
            FetchOutcome::Ok(fetched) => {
                let (convert_outcome, page_title) = if let Some(pre_conv) = pre_converted {
                    pre_conv
                } else {
                    let (conv, _, title) = convert_by_content_type_with_title(
                        fetched.content_type.as_deref(),
                        &fetched.body,
                        &fetched.final_url,
                    );
                    (conv, title)
                };

                match convert_outcome {
                    ConvertOutcome::Markdown(md) => {
                        let raw_doc_text = format!("Nguồn: {canonical_url}\n\n{md}");
                        let doc_text = truncate_utf8_bytes(&raw_doc_text, MAX_ONLINE_DOC_BYTES);
                        let doc_bytes = doc_text.len();
                        if self.used_bytes().saturating_add(doc_bytes) > MAX_ONLINE_TOTAL_BYTES {
                            let kept_old_at =
                                self.keep_prev_doc_if_fits(&canonical_url, prev_page, prev_doc);
                            self.record_error(
                                canonical_url,
                                "kho_du_lieu_day".to_owned(),
                                "Vượt giới hạn dung lượng kho online (32 MB)".to_owned(),
                                attempts,
                                kept_old_at,
                            );
                            self.hit_storage_limit = true;
                        } else {
                            let filename = url_to_filename(target_url);
                            let chunk_count = kb::split_chunks_with_context(
                                &doc_text,
                                &page_title,
                                &canonical_url,
                            )
                            .len();
                            let now = now_secs();
                            self.cat_bytes += doc_bytes;
                            self.updated_texts.insert(doc_id.clone(), doc_text);
                            self.next_docs.push(DocMeta {
                                id: doc_id.clone(),
                                category_id: self.cat_id.to_owned(),
                                filename,
                                size_bytes: doc_bytes,
                                chunk_count,
                                uploaded_at: now,
                                source_url: canonical_url.clone(),
                                title: page_title,
                            });
                            self.next_pages.insert(
                                canonical_url.clone(),
                                OnlinePageCache {
                                    url: canonical_url,
                                    doc_id,
                                    etag: fetched.etag.unwrap_or_default(),
                                    last_modified: fetched.last_modified.unwrap_or_default(),
                                    updated_at: now,
                                },
                            );
                        }
                    }
                    ConvertOutcome::NeedsJs { .. } => {
                        self.record_error(
                            canonical_url,
                            "can_javascript".to_owned(),
                            "trang cần JavaScript, chưa đọc được".to_owned(),
                            attempts,
                            0_u64,
                        );
                    }
                    ConvertOutcome::UnsupportedPdf => {
                        self.record_error(
                            canonical_url,
                            "chua_ho_tro_pdf".to_owned(),
                            "chưa hỗ trợ PDF".to_owned(),
                            attempts,
                            0_u64,
                        );
                    }
                    ConvertOutcome::UnsupportedContentType(ct) => {
                        if is_root {
                            self.record_error(
                                canonical_url,
                                "dinh_dang_khong_ho_tro".to_owned(),
                                format!("Không hỗ trợ định dạng: {ct}"),
                                attempts,
                                0_u64,
                            );
                        }
                    }
                    ConvertOutcome::Empty => {
                        if is_root {
                            self.record_error(
                                canonical_url,
                                "tai_lieu_rong".to_owned(),
                                "Trang không có nội dung văn bản".to_owned(),
                                attempts,
                                0_u64,
                            );
                        }
                    }
                }
            }
        }
    }
}

pub async fn sync_online_category(
    kb: Arc<KbStore>,
    cat_id: &str,
    ralo_port: u16,
    opts: OnlineSyncOptions,
) -> Result<OnlineSyncStatus, &'static str> {
    let cat = kb.get_category(cat_id).ok_or("khong_tim_thay")?;
    if cat.source_type != KbSourceKind::Online {
        return Err("nguon_khong_ho_tro_dong_bo");
    }
    let raw_url = cat.source_config.online_url.trim();
    if raw_url.is_empty() {
        return Err("ai_url_khong_hop_le");
    }
    let root_url = net_guard::validate_online_url(raw_url, ralo_port, opts.allow_private)?;

    let _guard = kb.try_begin_online_sync(cat_id)?;

    let prev_state = kb.online_state_snapshot(cat_id);
    let prev_docs = kb.list_docs(cat_id).unwrap_or_default();
    let secret = kb.get_secret(cat_id);
    let other_online_bytes = kb.online_total_bytes_excluding(cat_id);

    let prev_docs_by_id: HashMap<String, DocMeta> =
        prev_docs.iter().map(|d| (d.id.clone(), d.clone())).collect();

    let canonical_root_url = canonicalize_crawl_url(&root_url);
    let root_prev_page = prev_state.pages.get(&canonical_root_url);
    let root_prev_doc = root_prev_page
        .and_then(|p| prev_docs_by_id.get(&p.doc_id))
        .or_else(|| prev_docs_by_id.get(&url_to_doc_id(&canonical_root_url)));

    let auth = FetchAuth {
        root_url: &root_url,
        auth_type: cat.source_config.online_auth_type.as_str(),
        auth_header: cat.source_config.online_auth_header.as_str(),
        secret: secret.as_deref(),
    };
    let mut limiter = RateLimiter::new(opts.min_interval_ms);
    let max_pages = opts.max_pages.min(MAX_ONLINE_DOCS_PER_CATEGORY);

    let mut robots = RobotsRules::default();
    let mut discovery_mode: String;
    let mut targets: Vec<Url> = Vec::new();
    let mut prefetched_root: Option<Result<FetchOutcome, FetchError>> = None;
    let mut prefetched_root_converted: Option<(ConvertOutcome, String)> = None;
    let mut root_robots_blocked = false;
    let mut root_export_url: Option<Url> = None;
    let mut seen_targets: HashSet<String> = HashSet::new();
    let mut root_needs_discovery = false;

    if let Some(export_url) = rewrite_public_doc_url(&root_url) {
        discovery_mode = "direct".to_owned();
        root_export_url = Some(export_url.clone());
        if max_pages > 0_usize {
            let (inm, ims) = match (root_prev_page, root_prev_doc) {
                (Some(pp), Some(_)) => (non_empty_opt(&pp.etag), non_empty_opt(&pp.last_modified)),
                _ => (None, None),
            };
            let res = fetch_rate_limited(
                &mut limiter,
                &export_url,
                ralo_port,
                &opts,
                &auth,
                inm,
                ims,
                opts.max_page_bytes,
            )
            .await;
            prefetched_root = Some(res);
            targets.push(root_url.clone());
        }
    } else {
        if let Some(origin) = origin_url(&root_url)
            && let Ok(robots_url) = origin.join("robots.txt")
            && net_guard::validate_online_url(robots_url.as_str(), ralo_port, opts.allow_private)
                .is_ok()
            && let Ok(FetchOutcome::Ok(robots_resp)) = fetch_rate_limited(
                &mut limiter,
                &robots_url,
                ralo_port,
                &opts,
                &auth,
                None,
                None,
                ONLINE_MAX_ROBOTS_BYTES,
            )
            .await
            && !robots_resp.body.contains(&0_u8)
        {
            robots = parse_robots_txt(&String::from_utf8_lossy(&robots_resp.body));
        }

        if robots.is_allowed(&url_path_and_query(&root_url)) {
            let (inm, ims) = match (root_prev_page, root_prev_doc) {
                (Some(pp), Some(_)) => (non_empty_opt(&pp.etag), non_empty_opt(&pp.last_modified)),
                _ => (None, None),
            };
            let res = fetch_rate_limited(
                &mut limiter,
                &root_url,
                ralo_port,
                &opts,
                &auth,
                inm,
                ims,
                opts.max_page_bytes,
            )
            .await;
            prefetched_root = Some(res);
        } else {
            root_robots_blocked = true;
        }

        let is_direct_response = match &prefetched_root {
            Some(Ok(FetchOutcome::Ok(resp))) => {
                let mime = normalize_content_type(resp.content_type.as_deref());
                is_direct_non_html_mime(&mime)
            }
            Some(Ok(FetchOutcome::NotModified)) => {
                prev_state.status.discovery_mode == "direct" && prev_state.pages.len() <= 1_usize
            }
            _ => false,
        };

        if is_direct_response {
            discovery_mode = "direct".to_owned();
            if max_pages > 0_usize && !root_robots_blocked {
                targets.push(root_url.clone());
            }
        } else {
            let sitemap_urls = discover_sitemap_targets(
                &mut limiter,
                &root_url,
                &robots,
                ralo_port,
                &opts,
                &auth,
                max_pages,
            )
            .await;
            if !sitemap_urls.is_empty() {
                discovery_mode = "sitemap".to_owned();
                targets = sitemap_urls;
            } else {
                discovery_mode = "single_and_links".to_owned();
                if max_pages > 0_usize && !root_robots_blocked {
                    seen_targets.insert(canonical_root_url.clone());
                    targets.push(root_url.clone());
                }

                match &prefetched_root {
                    Some(Ok(FetchOutcome::Ok(root_resp))) => {
                        let (outcome, links, title) = convert_by_content_type_with_title(
                            root_resp.content_type.as_deref(),
                            &root_resp.body,
                            &root_resp.final_url,
                        );
                        prefetched_root_converted = Some((outcome, title));
                        for raw_link in links {
                            if targets.len() >= max_pages {
                                break;
                            }
                            let Ok(link_url) = Url::parse(&raw_link) else {
                                continue;
                            };
                            if !validate_crawl_candidate(
                                &link_url,
                                &root_url,
                                &robots,
                                ralo_port,
                                opts.allow_private,
                            ) {
                                continue;
                            }
                            let canon = canonicalize_crawl_url(&link_url);
                            if seen_targets.insert(canon) {
                                targets.push(link_url);
                            }
                        }
                    }
                    Some(Ok(FetchOutcome::NotModified)) => {
                        for prev_url in prev_state.pages.keys() {
                            if targets.len() >= max_pages {
                                break;
                            }
                            let Ok(prev_parsed) = Url::parse(prev_url) else {
                                continue;
                            };
                            if !validate_crawl_candidate(
                                &prev_parsed,
                                &root_url,
                                &robots,
                                ralo_port,
                                opts.allow_private,
                            ) {
                                continue;
                            }
                            let canon = canonicalize_crawl_url(&prev_parsed);
                            if seen_targets.insert(canon) {
                                targets.push(prev_parsed);
                            }
                        }
                    }
                    _ => {
                        if !root_robots_blocked {
                            root_needs_discovery = true;
                        }
                    }
                }
            }
        }
    }

    let mut accum = SyncAccum::new(cat_id, other_online_bytes, targets.len());
    let mut seen_doc_ids: HashSet<String> = HashSet::new();

    if root_robots_blocked && targets.is_empty() {
        accum.record_error(
            canonical_root_url.clone(),
            "robots_chan".to_owned(),
            "Bị chặn bởi robots.txt".to_owned(),
            1_u32,
            0_u64,
        );
    }

    let mut pending_retries: Vec<PendingRetry> = Vec::new();
    let total_targets = targets.len();
    for (idx, target_url) in targets.iter().enumerate() {
        if !robots.is_allowed(&url_path_and_query(target_url)) {
            continue;
        }
        let canonical_url = canonicalize_crawl_url(target_url);
        let is_root = canonical_url == canonical_root_url;
        let doc_id = url_to_doc_id(&canonical_url);
        if !seen_doc_ids.insert(doc_id.clone()) {
            continue;
        }

        let prev_page = prev_state.pages.get(&canonical_url);
        let prev_doc = prev_page
            .and_then(|p| prev_docs_by_id.get(&p.doc_id))
            .or_else(|| prev_docs_by_id.get(&doc_id));

        let fetch_url = if is_root {
            root_export_url.as_ref().unwrap_or(target_url).clone()
        } else {
            target_url.clone()
        };

        let outcome = if is_root && let Some(pre) = prefetched_root.take() {
            pre
        } else {
            let (inm, ims) = match (prev_page, prev_doc) {
                (Some(pp), Some(_)) => (non_empty_opt(&pp.etag), non_empty_opt(&pp.last_modified)),
                _ => (None, None),
            };
            fetch_rate_limited(
                &mut limiter,
                &fetch_url,
                ralo_port,
                &opts,
                &auth,
                inm,
                ims,
                opts.max_page_bytes,
            )
            .await
        };

        match outcome {
            Ok(ok_outcome) => {
                let pre_conv = if is_root {
                    prefetched_root_converted.take()
                } else {
                    None
                };
                accum.apply_success(
                    target_url,
                    canonical_url,
                    doc_id,
                    is_root,
                    ok_outcome,
                    pre_conv,
                    prev_page,
                    prev_doc,
                    1_u32,
                );
            }
            Err(fetch_err) => {
                if fetch_err.retryable
                    && opts.retry_max_rounds > 0_usize
                    && opts.retry_max_total_ms > 0_u64
                {
                    let reserved_bytes = accum.reserve_prev_doc_bytes(prev_doc);
                    pending_retries.push(PendingRetry {
                        target_url: target_url.clone(),
                        fetch_url,
                        canonical_url,
                        doc_id,
                        is_root,
                        attempts: 1_u32,
                        last_error: fetch_err,
                        reserved_bytes,
                    });
                } else {
                    accum.record_fetch_error(
                        canonical_url,
                        fetch_err,
                        1_u32,
                        prev_page,
                        prev_doc,
                    );
                }
            }
        }

        if (idx + 1_usize) % 5_usize == 0_usize || idx + 1_usize == total_targets {
            kb.update_online_progress(cat_id, accum.next_docs.len(), accum.error_count);
        }
        if accum.hit_storage_limit {
            break;
        }
    }

    let mut finalized_retries: Vec<PendingRetry> = Vec::new();
    let max_attempts_per_page: u32 = u32::try_from(opts.retry_max_rounds)
        .unwrap_or(u32::MAX)
        .saturating_add(1_u32);
    if opts.retry_max_rounds > 0_usize
        && opts.retry_max_total_ms > 0_u64
        && pending_retries.iter().any(|p| {
            (!accum.hit_storage_limit || p.reserved_bytes > 0_usize)
                && p.attempts < max_attempts_per_page
        })
    {
        let retry_started = Instant::now();
        let retry_budget = Duration::from_millis(opts.retry_max_total_ms);
        loop {
            let batch = std::mem::take(&mut pending_retries);
            let mut eligible: Vec<PendingRetry> = Vec::new();
            for item in batch {
                if (!accum.hit_storage_limit || item.reserved_bytes > 0_usize)
                    && item.attempts < max_attempts_per_page
                {
                    eligible.push(item);
                } else {
                    finalized_retries.push(item);
                }
            }
            if eligible.is_empty() {
                break;
            }
            let elapsed = retry_started.elapsed();
            if elapsed >= retry_budget {
                finalized_retries.extend(eligible);
                break;
            }
            let remaining = retry_budget - elapsed;
            let wait_ms = compute_round_retry_wait_ms(
                eligible.iter().map(|p| p.last_error.retry_after_s),
                opts.retry_delay_ms,
                opts.retry_max_delay_ms,
            );
            let wait_dur = Duration::from_millis(wait_ms);
            if wait_dur >= remaining {
                finalized_retries.extend(eligible);
                break;
            }
            if !wait_dur.is_zero() {
                sleep(wait_dur).await;
            }

            let mut next_pending: Vec<PendingRetry> = Vec::new();
            let mut budget_exhausted = false;
            let mut discovered_targets: Vec<Url> = Vec::new();

            for item in eligible {
                if budget_exhausted || (accum.hit_storage_limit && item.reserved_bytes == 0_usize) {
                    finalized_retries.push(item);
                    continue;
                }

                let prev_page = prev_state.pages.get(&item.canonical_url);
                let prev_doc = prev_page
                    .and_then(|p| prev_docs_by_id.get(&p.doc_id))
                    .or_else(|| prev_docs_by_id.get(&item.doc_id));
                let (inm, ims) = match (prev_page, prev_doc) {
                    (Some(pp), Some(_)) => {
                        (non_empty_opt(&pp.etag), non_empty_opt(&pp.last_modified))
                    }
                    _ => (None, None),
                };

                let res = match fetch_rate_limited_bounded(
                    &mut limiter,
                    retry_started,
                    retry_budget,
                    &item.fetch_url,
                    ralo_port,
                    &opts,
                    &auth,
                    inm,
                    ims,
                    opts.max_page_bytes,
                )
                .await
                {
                    BoundedFetchOutcome::Completed(inner) => inner,
                    BoundedFetchOutcome::TimedOutBeforeFetch => {
                        budget_exhausted = true;
                        finalized_retries.push(item);
                        continue;
                    }
                    BoundedFetchOutcome::TimedOutDuringFetch => {
                        budget_exhausted = true;
                        Err(FetchError::transient("ai_het_gio", "Hết thời gian thử lại"))
                    }
                };
                let attempts = item.attempts.saturating_add(1_u32);

                match res {
                    Ok(outcome) => {
                        accum.release_reserved_bytes(item.reserved_bytes);
                        let mut pre_conv: Option<(ConvertOutcome, String)> = None;
                        if item.is_root && root_needs_discovery {
                            root_needs_discovery = false;
                            match &outcome {
                                FetchOutcome::Ok(root_resp) => {
                                    let mime =
                                        normalize_content_type(root_resp.content_type.as_deref());
                                    if is_direct_non_html_mime(&mime) {
                                        discovery_mode = "direct".to_owned();
                                    } else {
                                        let (conv, links, title) =
                                            convert_by_content_type_with_title(
                                                root_resp.content_type.as_deref(),
                                                &root_resp.body,
                                                &root_resp.final_url,
                                            );
                                        pre_conv = Some((conv, title));
                                        let remaining_pages =
                                            max_pages.saturating_sub(seen_targets.len());
                                        collect_sitemap_urls(
                                            links,
                                            &root_url,
                                            &robots,
                                            ralo_port,
                                            opts.allow_private,
                                            remaining_pages,
                                            &mut seen_targets,
                                            &mut discovered_targets,
                                        );
                                    }
                                }
                                FetchOutcome::NotModified => {
                                    if prev_state.status.discovery_mode == "direct"
                                        && prev_state.pages.len() <= 1_usize
                                    {
                                        discovery_mode = "direct".to_owned();
                                    } else {
                                        let prev_urls: Vec<String> =
                                            prev_state.pages.keys().cloned().collect();
                                        let remaining_pages =
                                            max_pages.saturating_sub(seen_targets.len());
                                        collect_sitemap_urls(
                                            prev_urls,
                                            &root_url,
                                            &robots,
                                            ralo_port,
                                            opts.allow_private,
                                            remaining_pages,
                                            &mut seen_targets,
                                            &mut discovered_targets,
                                        );
                                    }
                                }
                            }
                        }
                        accum.apply_success(
                            &item.target_url,
                            item.canonical_url,
                            item.doc_id,
                            item.is_root,
                            outcome,
                            pre_conv,
                            prev_page,
                            prev_doc,
                            attempts,
                        );
                    }
                    Err(fetch_err) => {
                        if fetch_err.retryable {
                            let pending_item = PendingRetry {
                                target_url: item.target_url,
                                fetch_url: item.fetch_url,
                                canonical_url: item.canonical_url,
                                doc_id: item.doc_id,
                                is_root: item.is_root,
                                attempts,
                                last_error: fetch_err,
                                reserved_bytes: item.reserved_bytes,
                            };
                            if attempts < max_attempts_per_page && !budget_exhausted {
                                next_pending.push(pending_item);
                            } else {
                                finalized_retries.push(pending_item);
                            }
                        } else {
                            accum.release_reserved_bytes(item.reserved_bytes);
                            accum.record_fetch_error(
                                item.canonical_url,
                                fetch_err,
                                attempts,
                                prev_page,
                                prev_doc,
                            );
                        }
                    }
                }
            }

            for child_url in discovered_targets {
                if accum.hit_storage_limit {
                    break;
                }
                if !robots.is_allowed(&url_path_and_query(&child_url)) {
                    continue;
                }
                let canonical_url = canonicalize_crawl_url(&child_url);
                let doc_id = url_to_doc_id(&canonical_url);
                if !seen_doc_ids.insert(doc_id.clone()) {
                    continue;
                }

                let prev_page = prev_state.pages.get(&canonical_url);
                let prev_doc = prev_page
                    .and_then(|p| prev_docs_by_id.get(&p.doc_id))
                    .or_else(|| prev_docs_by_id.get(&doc_id));

                let bounded_outcome = if budget_exhausted {
                    BoundedFetchOutcome::TimedOutBeforeFetch
                } else {
                    let (inm, ims) = match (prev_page, prev_doc) {
                        (Some(pp), Some(_)) => {
                            (non_empty_opt(&pp.etag), non_empty_opt(&pp.last_modified))
                        }
                        _ => (None, None),
                    };
                    fetch_rate_limited_bounded(
                        &mut limiter,
                        retry_started,
                        retry_budget,
                        &child_url,
                        ralo_port,
                        &opts,
                        &auth,
                        inm,
                        ims,
                        opts.max_page_bytes,
                    )
                    .await
                };

                let res = match bounded_outcome {
                    BoundedFetchOutcome::Completed(inner) => inner,
                    BoundedFetchOutcome::TimedOutBeforeFetch => {
                        budget_exhausted = true;
                        let reserved_bytes = accum.reserve_prev_doc_bytes(prev_doc);
                        finalized_retries.push(PendingRetry {
                            target_url: child_url.clone(),
                            fetch_url: child_url,
                            canonical_url,
                            doc_id,
                            is_root: false,
                            attempts: 0_u32,
                            last_error: FetchError::transient(
                                "ai_het_gio",
                                "Hết thời gian thử lại",
                            ),
                            reserved_bytes,
                        });
                        continue;
                    }
                    BoundedFetchOutcome::TimedOutDuringFetch => {
                        budget_exhausted = true;
                        Err(FetchError::transient("ai_het_gio", "Hết thời gian thử lại"))
                    }
                };

                match res {
                    Ok(child_outcome) => {
                        accum.apply_success(
                            &child_url,
                            canonical_url,
                            doc_id,
                            false,
                            child_outcome,
                            None,
                            prev_page,
                            prev_doc,
                            1_u32,
                        );
                    }
                    Err(fetch_err) => {
                        if fetch_err.retryable {
                            let reserved_bytes = accum.reserve_prev_doc_bytes(prev_doc);
                            let pending_item = PendingRetry {
                                target_url: child_url.clone(),
                                fetch_url: child_url,
                                canonical_url,
                                doc_id,
                                is_root: false,
                                attempts: 1_u32,
                                last_error: fetch_err,
                                reserved_bytes,
                            };
                            if 1_u32 < max_attempts_per_page && !budget_exhausted {
                                next_pending.push(pending_item);
                            } else {
                                finalized_retries.push(pending_item);
                            }
                        } else {
                            accum.record_fetch_error(
                                canonical_url,
                                fetch_err,
                                1_u32,
                                prev_page,
                                prev_doc,
                            );
                        }
                    }
                }
            }

            pending_retries = next_pending;
            kb.update_online_progress(cat_id, accum.next_docs.len(), accum.error_count);
            if budget_exhausted || pending_retries.is_empty() {
                break;
            }
        }
    }

    for item in finalized_retries.into_iter().chain(pending_retries) {
        let prev_page = prev_state.pages.get(&item.canonical_url);
        let prev_doc = prev_page
            .and_then(|p| prev_docs_by_id.get(&p.doc_id))
            .or_else(|| prev_docs_by_id.get(&item.doc_id));
        accum.release_reserved_bytes(item.reserved_bytes);
        accum.record_fetch_error(
            item.canonical_url,
            item.last_error,
            item.attempts,
            prev_page,
            prev_doc,
        );
    }

    let next_ids: HashSet<&str> = accum.next_docs.iter().map(|d| d.id.as_str()).collect();
    let removed_doc_ids: Vec<String> = prev_docs
        .iter()
        .filter(|d| !next_ids.contains(d.id.as_str()))
        .map(|d| d.id.clone())
        .collect();
    let removed_count = removed_doc_ids.len();

    let last_scheduled_date = opts
        .scheduled_date
        .unwrap_or(prev_state.status.last_scheduled_date);

    let next_state = OnlineCategoryState {
        status: OnlineSyncStatus {
            syncing: false,
            last_sync_at: now_secs(),
            last_scheduled_date,
            page_count: accum.next_docs.len(),
            unchanged_count: accum.unchanged_count,
            removed_count,
            error_count: accum.error_count,
            recent_errors: accum.recent_errors,
            discovery_mode,
        },
        pages: accum.next_pages,
    };

    let kb_commit = Arc::clone(&kb);
    let cat_id_commit = cat_id.to_owned();
    let next_docs = accum.next_docs;
    let updated_texts = accum.updated_texts;
    let commit_res = tokio::task::spawn_blocking(move || {
        kb_commit.commit_online_sync(
            &cat_id_commit,
            next_docs,
            updated_texts,
            removed_doc_ids,
            next_state,
        )
    })
    .await;
    match commit_res {
        Ok(Ok(status)) => Ok(status),
        Ok(Err(code)) => {
            let kb_fail = Arc::clone(&kb);
            let cat_id_fail = cat_id.to_owned();
            let err_entry = OnlineSyncError {
                url: canonical_root_url,
                code: code.to_owned(),
                message: "Không lưu được dữ liệu đồng bộ".to_owned(),
                at: now_secs(),
                attempts: 1_u32,
                kept_old_at: 0_u64,
            };
            let _ = tokio::task::spawn_blocking(move || {
                kb_fail.fail_online_sync(&cat_id_fail, err_entry)
            })
            .await;
            Err(code)
        }
        Err(_) => Err("khong_luu_duoc_kb"),
    }
}

pub fn parse_hhmm(raw: &str) -> Option<(u32, u32)> {
    let trimmed = raw.trim();
    if !valid_hhmm(trimmed) {
        return None;
    }
    let (hh_str, mm_str) = trimmed.split_once(':')?;
    let hh = hh_str.parse::<u32>().ok()?;
    let mm = mm_str.parse::<u32>().ok()?;
    Some((hh, mm))
}

pub fn should_run_scheduled_sync(
    cat: &Category,
    status: &OnlineSyncStatus,
    now_secs: u64,
    tz_offset_min: i32,
) -> Option<String> {
    if cat.source_type != KbSourceKind::Online
        || cat.source_config.online_url.trim().is_empty()
        || status.syncing
    {
        return None;
    }
    let target = parse_hhmm(&cat.source_config.online_refresh_time).unwrap_or((3_u32, 0_u32));
    let (y, m, d, hh, mm, _) = local_ymd_hms(now_secs as i64, tz_offset_min);
    let today = format!("{y:04}-{m:02}-{d:02}");
    if status.last_scheduled_date == today {
        return None;
    }
    if (hh, mm) < target {
        return None;
    }
    if status.last_sync_at > 0_u64 && now_secs.saturating_sub(status.last_sync_at) < 3600_u64 {
        return None;
    }
    Some(today)
}

pub async fn run_scheduled_online_syncs(
    kb: Arc<KbStore>,
    ralo_port: u16,
    now_secs: u64,
    tz_offset_min: i32,
) {
    let categories = kb.list_categories();
    for cat in categories {
        if cat.source_type != KbSourceKind::Online {
            continue;
        }
        let status = kb.online_status(&cat.id).unwrap_or_default();
        if let Some(today) = should_run_scheduled_sync(&cat, &status, now_secs, tz_offset_min) {
            let opts = OnlineSyncOptions {
                scheduled_date: Some(today),
                ..OnlineSyncOptions::production()
            };
            let _ = sync_online_category(Arc::clone(&kb), &cat.id, ralo_port, opts).await;
        }
    }
}
