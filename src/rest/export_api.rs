//! Xuất lịch sử hội thoại ra TXT / HTML / JSON (tối đa 50.000 tin; tệp đính kèm chỉ gắn liên kết).
use std::{fmt::Write as _, sync::Arc};

use axum::{
    extract::{Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

use super::{App, error};

const EXPORT_LIMIT: usize = 50_000;
const DEFAULT_TZ_OFFSET_MIN: i32 = 420;

fn valid_thread_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && !id.chars().any(char::is_control)
}

/// Đổi ngày lịch Gregorian `(year, month, day)` sang số ngày tính từ Unix epoch `1970-01-01`.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - if month <= 2_u32 { 1_i64 } else { 0_i64 };
    let era: i64 = if y >= 0_i64 { y } else { y - 399_i64 } / 400_i64;
    let yoe: u64 = (y - era * 400_i64) as u64;
    let m: u64 = u64::from(month);
    let d: u64 = u64::from(day);
    let doy: u64 = (153_u64 * (if m > 2_u64 { m - 3_u64 } else { m + 9_u64 }) + 2_u64) / 5_u64 + d - 1_u64;
    let doe: u64 = yoe * 365_u64 + yoe / 4_u64 - yoe / 100_u64 + doy;
    era * 146_097_i64 + (doe as i64) - 719_468_i64
}

fn is_leap_year(year: i64) -> bool {
    (year % 4_i64 == 0_i64 && year % 100_i64 != 0_i64) || (year % 400_i64 == 0_i64)
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

fn parse_ymd_date(raw: &str) -> Option<(i64, u32, u32)> {
    let b = raw.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    if !b[0..4].iter().all(u8::is_ascii_digit)
        || !b[5..7].iter().all(u8::is_ascii_digit)
        || !b[8..10].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let year: i64 = raw[0..4].parse().ok()?;
    let month: u32 = raw[5..7].parse().ok()?;
    let day: u32 = raw[8..10].parse().ok()?;
    if !(1_u32..=12_u32).contains(&month) || !(1_u32..=days_in_month(year, month)).contains(&day) {
        return None;
    }
    Some((year, month, day))
}

fn parse_bound_ts(raw: Option<&String>, tz_offset_min: i32, end_of_day: bool) -> Result<Option<f64>, &'static str> {
    let Some(val) = raw.map(|s| s.trim()).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if let Some((y, m, d)) = parse_ymd_date(val) {
        let day_start_secs = days_from_civil(y, m, d)
            .saturating_mul(86_400_i64)
            .saturating_sub((tz_offset_min as i64).saturating_mul(60_i64));
        let ts = if end_of_day {
            (day_start_secs.saturating_add(86_399_i64)) as f64 + 0.999
        } else {
            day_start_secs as f64
        };
        return Ok(Some(ts));
    }
    let num: f64 = val.parse().map_err(|_| "thoi_gian_khong_hop_le")?;
    if !num.is_finite() || num < 0.0 {
        return Err("thoi_gian_khong_hop_le");
    }
    let secs = if num > 1e12 { num / 1000.0 } else { num };
    Ok(Some(secs))
}

fn normalize_ts_secs(v: &Value) -> Option<f64> {
    let raw = v.as_f64().or_else(|| v.as_i64().map(|n| n as f64))?;
    if !raw.is_finite() || raw <= 0.0 {
        return None;
    }
    Some(if raw > 1e12 { raw / 1000.0 } else { raw })
}

fn format_local_dmy_hms(ts_secs: f64, tz_offset_min: i32) -> String {
    let (y, m, d, hh, mm, ss) = crate::backup::local_ymd_hms(ts_secs as i64, tz_offset_min);
    format!("{d:02}/{m:02}/{y:04} {hh:02}:{mm:02}:{ss:02}")
}

pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

pub fn safe_export_href(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 4096 {
        return None;
    }
    if trimmed
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '\'' | '<' | '>' | '`' | '\\'))
    {
        return None;
    }
    let lower_prefix = trimmed.get(..8).map(str::to_ascii_lowercase);
    let is_http = trimmed
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case("http://"))
        || lower_prefix.as_deref() == Some("https://");
    let is_local_download = trimmed.starts_with("/api/file/download?") && !trimmed.contains("..");
    if is_http || is_local_download {
        Some(trimmed)
    } else {
        None
    }
}

// Referer/Origin phản ánh HTTPS ngoài reverse proxy; ingress_prefix đã được xác thực.
fn download_base(headers: &HeaderMap, uri: &Uri, prefix: Option<&str>) -> Option<String> {
    let requested_origin = super::receive::query(uri).get("origin").and_then(|raw| {
        let url = reqwest::Url::parse(raw).ok()?;
        (matches!(url.scheme(), "http" | "https") && url.host_str().is_some()
            && url.username().is_empty() && url.password().is_none()
            && url.path() == "/" && url.query().is_none() && url.fragment().is_none())
            .then(|| url.origin().ascii_serialization())
    });
    let origin = requested_origin.or_else(|| [header::ORIGIN, header::REFERER].iter().find_map(|key| {
        let url = reqwest::Url::parse(headers.get(key)?.to_str().ok()?).ok()?;
        matches!(url.scheme(), "http" | "https").then(|| url.origin().ascii_serialization())
    })).or_else(|| {
        let host = uri.authority().map(|a| a.as_str())
            .or_else(|| headers.get(header::HOST)?.to_str().ok())?;
        let url = reqwest::Url::parse(&format!("{}://{host}", uri.scheme_str().unwrap_or("http"))).ok()?;
        matches!(url.scheme(), "http" | "https").then(|| url.origin().ascii_serialization())
    })?;
    Some(format!("{origin}{}", prefix.unwrap_or("")))
}

fn download_base_with_public_domain(
    headers: &HeaderMap,
    uri: &Uri,
    prefix: Option<&str>,
    public_domain: Option<&str>,
) -> Option<String> {
    if let Some(domain) = public_domain.and_then(crate::store::Store::normalize_public_domain) {
        return Some(format!("https://{domain}"));
    }
    download_base(headers, uri, prefix)
}

fn attachment_info(msg: &Value, kind: &str, thread_id: &str, base: Option<&str>, account: &str) -> Option<(String, String)> {
    let msg_kind = msg["kind"].as_str().unwrap_or("");
    let raw_url = [
        msg["file_url"].as_str(),
        msg["raw"]["content"]["href"].as_str(),
        msg["thumb_url"].as_str(),
        msg["raw"]["content"]["thumb"].as_str(),
    ]
    .into_iter()
    .flatten()
    .filter_map(safe_export_href)
    .find(|url| !url.starts_with('/'))
    .map(str::to_owned);

    let file_name = msg["file_name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| match msg_kind {
            "photo" => "Ảnh",
            "video" => "Video",
            "voice" => "Tin nhắn thoại",
            _ => "Tệp đính kèm",
        })
        .to_owned();

    if let Some(url) = raw_url {
        return Some((file_name, url));
    }

    if matches!(msg_kind, "photo" | "video" | "voice" | "file") && msg["e2ee"] != true {
        let msg_id = crate::store::first(msg, &["id", "client_id", "global_msg_id"]);
        if !msg_id.is_empty() {
            let tid_enc = percent_encoding::utf8_percent_encode(thread_id, percent_encoding::NON_ALPHANUMERIC);
            let kind_enc = percent_encoding::utf8_percent_encode(kind, percent_encoding::NON_ALPHANUMERIC);
            let mid_enc = percent_encoding::utf8_percent_encode(&msg_id, percent_encoding::NON_ALPHANUMERIC);
            let base = base?;
            let account_enc = percent_encoding::utf8_percent_encode(account, percent_encoding::NON_ALPHANUMERIC);
            let local_url = format!(
                "{base}/api/file/download?account={account_enc}&thread_id={tid_enc}&type={kind_enc}&thread_type={kind_enc}&msg_id={mid_enc}"
            );
            if let Some(safe) = safe_export_href(&local_url) {
                return Some((file_name, safe.to_owned()));
            }
        }
    }
    None
}

fn resolve_sender_name(
    msg: &Value,
    own: &str,
    account_name: &str,
    book: &crate::zalo::contacts::ContactBook,
) -> String {
    let sender_id = msg["sender_id"].as_str().unwrap_or("");
    let is_self = msg["is_self"] == true || (!own.is_empty() && sender_id == own);
    let raw_name = msg["sender_name"].as_str().unwrap_or("").trim();
    if is_self {
        if !raw_name.is_empty() && raw_name != "0" {
            return raw_name.to_owned();
        }
        if !account_name.is_empty() {
            return account_name.to_owned();
        }
        return "Tôi".to_owned();
    }
    if crate::zalo::contacts::is_valid_display_name(raw_name, sender_id) {
        return raw_name.to_owned();
    }
    if let Some(resolved) = book.name("user", sender_id) {
        return resolved;
    }
    if !sender_id.is_empty() {
        sender_id.to_owned()
    } else {
        "Không rõ".to_owned()
    }
}

struct ExportRow {
    sender: String,
    is_self: bool,
    time_local: String,
    time_secs: Option<f64>,
    kind: String,
    text: String,
    recalled: bool,
    expired: bool,
    ralo_deleted: bool,
    ralo_deleted_at: Option<f64>,
    ralo_deleted_mode: String,
    ralo_deleted_result: String,
    reply_sender: String,
    reply_text: String,
    attachment: Option<(String, String)>,
}

fn build_rows(
    messages: &[Value],
    kind: &str,
    thread_id: &str,
    own: &str,
    account_name: &str,
    book: &crate::zalo::contacts::ContactBook,
    tz_offset_min: i32,
    download_base: Option<&str>,
    account: &str,
) -> Vec<ExportRow> {
    messages
        .iter()
        .map(|msg| {
            let sender_id = msg["sender_id"].as_str().unwrap_or("");
            let is_self = msg["is_self"] == true || (!own.is_empty() && sender_id == own);
            let sender = resolve_sender_name(msg, own, account_name, book);
            let time_secs = normalize_ts_secs(&msg["time"]);
            let time_local = time_secs
                .map(|t| format_local_dmy_hms(t, tz_offset_min))
                .unwrap_or_default();
            let msg_kind = msg["kind"].as_str().unwrap_or("text").to_owned();
            let recalled = msg["recalled"] == true;
            let expired = msg["expired"] == true;
            let ralo_deleted = msg["ralo_deleted"] == true;
            let ralo_deleted_at = msg["ralo_deleted_at"].as_f64();
            let ralo_deleted_mode = msg["ralo_deleted_mode"].as_str().unwrap_or("").to_owned();
            let ralo_deleted_result = msg["ralo_deleted_result"].as_str().unwrap_or("").to_owned();
            let mut text_val = msg["text"].as_str().unwrap_or("").to_owned();
            if text_val.is_empty() && msg["sticker"].is_object() {
                text_val = "[Sticker]".to_owned();
            }
            if recalled && text_val.is_empty() {
                text_val = "Tin nhắn đã thu hồi".to_owned();
            }
            let reply_sender = msg["reply_to"]["sender_name"]
                .as_str()
                .or_else(|| msg["reply_to"]["sender_id"].as_str())
                .or_else(|| msg["reply_to"]["owner"].as_str())
                .unwrap_or("")
                .trim()
                .to_owned();
            let reply_text = msg["reply_to"]["text"].as_str().unwrap_or("").trim().to_owned();
            let attachment = attachment_info(msg, kind, thread_id, download_base, account);
            ExportRow {
                sender,
                is_self,
                time_local,
                time_secs,
                kind: msg_kind,
                text: text_val,
                recalled,
                expired,
                ralo_deleted,
                ralo_deleted_at,
                ralo_deleted_mode,
                ralo_deleted_result,
                reply_sender,
                reply_text,
                attachment,
            }
        })
        .collect()
}

fn render_txt(
    thread_title: &str,
    kind: &str,
    thread_id: &str,
    account_display: &str,
    exported_at_local: &str,
    truncated: bool,
    rows: &[ExportRow],
) -> String {
    let mut out = String::with_capacity(rows.len() * 96 + 256);
    let _ = writeln!(out, "=== XUẤT LỊCH SỬ TRÒ CHUYỆN RALO ===");
    let _ = writeln!(out, "Hội thoại: {thread_title} ({kind}: {thread_id})");
    if !account_display.is_empty() {
        let _ = writeln!(out, "Tài khoản: {account_display}");
    }
    let _ = writeln!(out, "Xuất lúc: {exported_at_local}");
    let _ = writeln!(
        out,
        "Số tin nhắn: {}{}",
        rows.len(),
        if truncated { " (đã cắt ở giới hạn 50.000 tin)" } else { "" }
    );
    let _ = writeln!(out, "========================================");
    let _ = writeln!(out);

    for row in rows {
        let ts = if row.time_local.is_empty() {
            "?"
        } else {
            row.time_local.as_str()
        };
        let recall_tag = if row.recalled { " [Đã thu hồi]" } else { "" };
        let expired_tag = if row.expired { " [Đã tự huỷ (máy chủ)]" } else { "" };
        let ralo_deleted_tag = if row.ralo_deleted { " [Đã tự xoá (Ralo)]" } else { "" };
        let _ = writeln!(out, "[{ts}] {}{recall_tag}{expired_tag}{ralo_deleted_tag}:", row.sender);
        if !row.reply_text.is_empty() || !row.reply_sender.is_empty() {
            let _ = writeln!(out, "  > Trả lời {}: {}", row.reply_sender, row.reply_text);
        }
        if !row.text.is_empty() {
            let _ = writeln!(out, "  {}", row.text);
        }
        if let Some((fname, href)) = &row.attachment {
            let _ = writeln!(out, "  [Đính kèm: {fname}] {href}");
        }
        let _ = writeln!(out);
    }
    out
}

fn render_html(
    thread_title: &str,
    kind: &str,
    thread_id: &str,
    account_display: &str,
    exported_at_local: &str,
    truncated: bool,
    rows: &[ExportRow],
) -> String {
    let mut out = String::with_capacity(rows.len() * 240 + 2048);
    let title_esc = escape_html(thread_title);
    let kind_esc = escape_html(kind);
    let tid_esc = escape_html(thread_id);
    let acct_esc = escape_html(account_display);
    let exp_esc = escape_html(exported_at_local);
    let trunc_note = if truncated {
        " (đã đạt giới hạn 50.000 tin)"
    } else {
        ""
    };

    out.push_str(
        r##"<!DOCTYPE html>
<html lang="vi">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src https: http:; base-uri 'none'; form-action 'none'">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Xuất lịch sử — "##,
    );
    out.push_str(&title_esc);
    out.push_str(
        r##"</title>
<style>
body{font-family:system-ui,-apple-system,Segoe UI,Roboto,sans-serif;background:#f4f6f8;color:#1b2430;margin:0;padding:24px;}
.wrap{max-width:860px;margin:0 auto;background:#fff;border:1px solid #dfe4ea;border-radius:12px;padding:24px;}
h1{font-size:20px;margin:0 0 8px 0;}
.meta{color:#5a6577;font-size:13px;line-height:1.6;margin-bottom:20px;padding-bottom:14px;border-bottom:1px solid #e6ebf0;}
.msg{padding:10px 14px;margin-bottom:10px;border-radius:10px;background:#f8fafc;border:1px solid #e9eef4;}
.msg.self{background:#eef5ff;border-color:#d4e4ff;}
.head{display:flex;justify-content:space-between;gap:12px;font-size:13px;margin-bottom:4px;}
.sender{font-weight:600;color:#111827;}
.time{color:#6b7280;font-variant-numeric:tabular-nums;}
.quote{font-size:12px;color:#4b5563;border-left:3px solid #cbd5e1;padding-left:8px;margin:4px 0 6px 0;}
.text{white-space:pre-wrap;word-break:break-word;font-size:14px;line-height:1.5;}
.att{margin-top:6px;font-size:13px;}
.att a{color:#0b57d0;text-decoration:none;word-break:break-all;}
.att a:hover{text-decoration:underline;}
.recalled{font-style:italic;color:#6b7280;}
.msg.expired{opacity:0.75;}
.expired-badge{font-size:12px;color:#6b7280;margin-left:6px;}
</style>
</head>
<body>
<div class="wrap">
<h1>"##,
    );
    out.push_str(&title_esc);
    out.push_str(r##"</h1><div class="meta">"##);
    let _ = write!(out, "Hội thoại: <strong>{kind_esc}</strong> · <code>{tid_esc}</code><br>");
    if !acct_esc.is_empty() {
        let _ = write!(out, "Tài khoản: {acct_esc}<br>");
    }
    let _ = write!(
        out,
        "Xuất lúc: {exp_esc} · Số tin nhắn: {}{}</div>",
        rows.len(),
        escape_html(trunc_note)
    );

    for row in rows {
        let cls = match (row.is_self, row.expired || row.ralo_deleted) {
            (true, true) => "msg self expired",
            (true, false) => "msg self",
            (false, true) => "msg expired",
            (false, false) => "msg",
        };
        let sender_esc = escape_html(&row.sender);
        let time_esc = escape_html(&row.time_local);
        let exp_badge = if row.expired {
            r##" <span class="expired-badge">[Đã tự huỷ (máy chủ)]</span>"##
        } else {
            ""
        };
        let ralo_del_badge = if row.ralo_deleted {
            r##" <span class="expired-badge">[Đã tự xoá (Ralo)]</span>"##
        } else {
            ""
        };
        let _ = write!(
            out,
            r##"<div class="{cls}"><div class="head"><span class="sender">{sender_esc}{exp_badge}{ralo_del_badge}</span><span class="time">{time_esc}</span></div>"##
        );
        if !row.reply_text.is_empty() || !row.reply_sender.is_empty() {
            let rs_esc = escape_html(&row.reply_sender);
            let rt_esc = escape_html(&row.reply_text);
            let _ = write!(out, r##"<div class="quote">Trả lời {rs_esc}: {rt_esc}</div>"##);
        }
        if !row.text.is_empty() {
            let text_esc = escape_html(&row.text);
            if row.recalled {
                let _ = write!(out, r##"<div class="text recalled">{text_esc} [Đã thu hồi]</div>"##);
            } else {
                let _ = write!(out, r##"<div class="text">{text_esc}</div>"##);
            }
        } else if row.recalled {
            out.push_str(r##"<div class="text recalled">[Đã thu hồi]</div>"##);
        }
        if let Some((fname, href)) = &row.attachment {
            if let Some(valid_href) = safe_export_href(href) {
                let fname_esc = escape_html(fname);
                let href_esc = escape_html(valid_href);
                let _ = write!(
                    out,
                    r##"<div class="att">Đính kèm: <a href="{href_esc}" target="_blank" rel="noopener noreferrer">{fname_esc}</a></div>"##
                );
            }
        }
        out.push_str("</div>");
    }

    out.push_str("</div></body></html>");
    out
}

fn content_disposition_attachment(title: &str, id: &str, ext: &str) -> String {
    let clean_part = |s: &str, max_chars: usize| -> String {
        s.trim()
            .chars()
            .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | '"' | ';'))
            .take(max_chars)
            .collect::<String>()
            .trim()
            .to_owned()
    };
    let short_title = clean_part(title, 64_usize);
    let short_id = clean_part(id, 32_usize);
    let clean_ext = clean_part(ext, 8_usize);
    let clean_utf8 = match (short_title.is_empty(), short_id.is_empty()) {
        (false, false) => format!("ralo-{short_title}-{short_id}.{clean_ext}"),
        (true, false) => format!("ralo-{short_id}.{clean_ext}"),
        (false, true) => format!("ralo-{short_title}.{clean_ext}"),
        (true, true) => format!("ralo-export.{clean_ext}"),
    };
    let ascii: String = clean_utf8
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._- ".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let ascii = if ascii.trim().is_empty() {
        format!("ralo-export.{clean_ext}")
    } else {
        ascii
    };
    let utf8 = percent_encoding::utf8_percent_encode(&clean_utf8, percent_encoding::NON_ALPHANUMERIC);
    format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{utf8}")
}

pub(super) async fn export_thread(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    uri: Uri,
) -> Response {
    let ingress = match super::receive::local_ingress(&app, &headers) {
        Ok(r) => r,
        Err(e) => return e,
    };
    if !valid_thread_id(&id) {
        return error(StatusCode::BAD_REQUEST, "thread_id_khong_hop_le");
    }
    let params = super::receive::query(&uri);
    let kind = match super::receive::thread_type(&params) {
        Ok(k) => k,
        Err(e) => return e,
    };
    let format = params
        .get("format")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "html".to_owned());
    if !matches!(format.as_str(), "txt" | "html" | "json") {
        return error(StatusCode::BAD_REQUEST, "format_khong_hop_le");
    }
    let tz_offset_min: i32 = match params.get("tz_offset_min").filter(|s| !s.is_empty()) {
        Some(raw) => match raw.trim().parse::<i32>() {
            Ok(v) if (-720_i32..=840_i32).contains(&v) => v,
            _ => return error(StatusCode::BAD_REQUEST, "tz_offset_khong_hop_le"),
        },
        None => DEFAULT_TZ_OFFSET_MIN,
    };
    let from_ts = match parse_bound_ts(params.get("from"), tz_offset_min, false) {
        Ok(v) => v,
        Err(code) => return error(StatusCode::BAD_REQUEST, code),
    };
    let to_ts = match parse_bound_ts(params.get("to"), tz_offset_min, true) {
        Ok(v) => v,
        Err(code) => return error(StatusCode::BAD_REQUEST, code),
    };
    if let (Some(f), Some(t)) = (from_ts, to_ts) {
        if f > t {
            return error(StatusCode::BAD_REQUEST, "khoang_thoi_gian_khong_hop_le");
        }
    }

    let include_expired = super::receive::include_expired_param(&params);

    let id_map_opt = (app.zalo.mode() == crate::accounts::SessionMode::Mobile)
        .then(|| app.zalo.mobile.id_map());
    let (canonical, aliases) = if let Some(ref id_map) = id_map_opt {
        let id_kind = if kind == "group" {
            crate::mobile::id_map::IdKind::Group
        } else {
            crate::mobile::id_map::IdKind::User
        };
        let canonical = id_map.canonical_id(id_kind, &id);
        let mut aliases = id_map.alias_ids(id_kind, &id);
        if aliases.is_empty() {
            aliases.push(id.clone());
        }
        (if canonical.is_empty() { id.clone() } else { canonical }, Some(aliases))
    } else {
        (id.clone(), None)
    };

    let store = ingress.store.clone();
    let kind_q = kind.clone();
    let id_q = id.clone();
    let exported = tokio::task::spawn_blocking(move || {
        let policy = store.zalo_ttl_expired_policy();
        if policy == crate::store::ZaloTtlExpiredPolicy::Delete {
            let now = crate::auth::now();
            if let Some(ref aliases) = aliases {
                let _ = store.purge_expired_zalo_ttl_in_threads_if_enabled(&kind_q, aliases, now);
            } else {
                let _ = store.purge_expired_zalo_ttl_in_threads_if_enabled(&kind_q, std::slice::from_ref(&id_q), now);
            }
        }
        let vis = crate::store::ExpiredVisibility {
            include_server_ttl: include_expired && policy == crate::store::ZaloTtlExpiredPolicy::Keep,
            include_ralo_deleted: include_expired,
        };
        if let Some(aliases) = aliases {
            store.export_messages_many_with_visibility(&kind_q, &aliases, from_ts, to_ts, EXPORT_LIMIT, vis)
        } else {
            store.export_messages_with_visibility(&kind_q, &id_q, from_ts, to_ts, EXPORT_LIMIT, vis)
        }
    })
    .await;
    let (mut messages, truncated) = match exported {
        Ok(Ok(pair)) => pair,
        Ok(Err(_)) | Err(_) => return error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"),
    };
    let book = app.zalo.local_contact_book();
    if let Some(ref id_map) = id_map_opt {
        for m in &mut messages {
            m["thread_id"] = json!(canonical);
            if let Some(sid) = m["sender_id"].as_str().map(str::to_owned)
                && !sid.is_empty()
            {
                let canon_sid = id_map.canonical_id(crate::mobile::id_map::IdKind::User, &sid);
                if canon_sid != sid {
                    if let Some(sname) = m["sender_name"].as_str().map(str::to_owned)
                        && !crate::zalo::contacts::is_valid_display_name(&sname, &sid)
                    {
                        m["sender_name"] = json!(
                            book.name("user", &canon_sid)
                                .or_else(|| book.name("user", &sid))
                                .unwrap_or_default()
                        );
                    }
                    m["sender_id"] = json!(canon_sid);
                }
            }
            for rkey in ["sender_id", "owner"] {
                if let Some(rsid) = m["reply_to"][rkey].as_str().map(str::to_owned)
                    && !rsid.is_empty()
                {
                    let canon_rsid =
                        id_map.canonical_id(crate::mobile::id_map::IdKind::User, &rsid);
                    if canon_rsid != rsid {
                        m["reply_to"][rkey] = json!(canon_rsid);
                    }
                }
            }
        }
    }
    let own = ingress.own_uid().to_owned();
    let uid = ingress.store.uid().to_owned();
    let (account_label, account_name, root_runtime) = {
        let accounts = app.accounts.lock().unwrap();
        let label = accounts.metadata.label(&uid);
        let (display_name, _avatar) = accounts.metadata.profile(&uid);
        (label.to_owned(), display_name.to_owned(), accounts.root.clone())
    };
    let account_display = if !account_label.is_empty() && !account_name.is_empty() {
        format!("{account_label} ({account_name})")
    } else if !account_label.is_empty() {
        account_label.clone()
    } else if !account_name.is_empty() {
        account_name.clone()
    } else {
        uid.clone()
    };
    let thread_title = book.name(&kind, &canonical).unwrap_or_else(|| canonical.clone());
    let now = crate::auth::now();
    let exported_at_local = format_local_dmy_hms(now, tz_offset_min);
    let public_domain = ingress.store.public_domain().or_else(|| {
        root_runtime.local_ingress().and_then(|r| r.store.public_domain())
    });
    let download_base = download_base_with_public_domain(
        &headers,
        &uri,
        app.ingress_prefix.as_deref(),
        public_domain.as_deref(),
    );
    let rows = build_rows(
        &messages,
        &kind,
        &canonical,
        &own,
        &account_name,
        &book,
        tz_offset_min,
        download_base.as_deref(),
        &uid,
    );

    let disposition = content_disposition_attachment(&thread_title, &canonical, &format);
    let mut resp_headers = HeaderMap::new();
    resp_headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Ok(hv) = HeaderValue::from_str(&disposition) {
        resp_headers.insert(header::CONTENT_DISPOSITION, hv);
    }

    match format.as_str() {
        "txt" => {
            resp_headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/plain; charset=utf-8"),
            );
            let body = render_txt(
                &thread_title,
                &kind,
                &canonical,
                &account_display,
                &exported_at_local,
                truncated,
                &rows,
            );
            (resp_headers, body).into_response()
        }
        "html" => {
            resp_headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/html; charset=utf-8"),
            );
            resp_headers.insert(
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_static(
                    "default-src 'none'; style-src 'unsafe-inline'; img-src https: http:; base-uri 'none'; form-action 'none'",
                ),
            );
            let body = render_html(
                &thread_title,
                &kind,
                &canonical,
                &account_display,
                &exported_at_local,
                truncated,
                &rows,
            );
            (resp_headers, body).into_response()
        }
        _ => {
            resp_headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json; charset=utf-8"),
            );
            let json_rows: Vec<Value> = rows
                .iter()
                .map(|r| {
                    let mut obj = json!({
                        "sender_name": r.sender,
                        "is_self": r.is_self,
                        "time": r.time_secs,
                        "time_local": r.time_local,
                        "kind": r.kind,
                        "text": r.text,
                        "recalled": r.recalled,
                        "attachment_name": r.attachment.as_ref().map(|(n, _)| n.as_str()),
                        "attachment_url": r.attachment.as_ref().map(|(_, u)| u.as_str()),
                    });
                    if r.expired {
                        obj["expired"] = json!(true);
                    }
                    if r.ralo_deleted {
                        obj["ralo_deleted"] = json!(true);
                        obj["ralo_deleted_at"] = json!(r.ralo_deleted_at);
                        obj["ralo_deleted_mode"] = json!(r.ralo_deleted_mode);
                        obj["ralo_deleted_result"] = json!(r.ralo_deleted_result);
                    }
                    obj
                })
                .collect();
            let payload = json!({
                "thread_id": canonical,
                "thread_type": kind,
                "thread_title": thread_title,
                "account_uid": uid,
                "account_label": account_display,
                "exported_at": now,
                "exported_at_local": exported_at_local,
                "tz_offset_min": tz_offset_min,
                "from_ts": from_ts,
                "to_ts": to_ts,
                "count": json_rows.len(),
                "truncated": truncated,
                "messages": json_rows,
            });
            let bytes = serde_json::to_vec_pretty(&payload).unwrap_or_else(|_| b"{}".to_vec());
            (resp_headers, bytes).into_response()
        }
    }
}

#[cfg(test)]
mod regression_tests {
    use super::*;

    #[test]
    fn fallback_download_keeps_https_ingress_and_encodes_account_and_ids() {
        let mut headers = HeaderMap::new();
        headers.insert(header::REFERER, HeaderValue::from_static("https://ha.example:8123/panel"));
        headers.insert(header::HOST, HeaderValue::from_static("internal:3000"));
        let uri: Uri = "/api/thread/peer/export".parse().unwrap();
        let base = download_base(&headers, &uri, Some("/api/hassio_ingress/abcdefgh")).unwrap();
        let msg = json!({"id":"m &1","kind":"file","file_name":"doc.pdf"});
        let (_, href) = attachment_info(&msg, "user", "peer/a", Some(&base), "two+2").unwrap();
        let url = reqwest::Url::parse(&href).unwrap();
        assert_eq!(url.scheme(), "https");
        assert_eq!(url.host_str(), Some("ha.example"));
        assert_eq!(url.port(), Some(8123));
        assert_eq!(url.path(), "/api/hassio_ingress/abcdefgh/api/file/download");
        let params: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(params["account"], "two+2");
        assert_eq!(params["thread_id"], "peer/a");
        assert_eq!(params["msg_id"], "m &1");
        let mut encrypted = msg.clone();
        encrypted["e2ee"] = json!(true);
        assert!(attachment_info(&encrypted, "user", "peer", Some(&base), "two").is_none());
        assert!(attachment_info(&msg, "user", "peer", None, "two").is_none());
        let no_referrer: Uri = "/api/thread/peer/export?origin=https%3A%2F%2Fralo.example".parse().unwrap();
        assert_eq!(download_base(&HeaderMap::new(), &no_referrer, None).as_deref(), Some("https://ralo.example"));
        for raw in ["javascript:alert(1)", "https://user:secret@evil.example", "https://evil.example/path"] {
            let mut uri = reqwest::Url::parse("http://local/api/thread/peer/export").unwrap();
            uri.query_pairs_mut().append_pair("origin", raw);
            let uri: Uri = uri.as_str().parse().unwrap();
            assert_eq!(download_base(&headers, &uri, None).as_deref(), Some("https://ha.example:8123"));
        }
        let remote = json!({"kind":"file","file_url":"https://cdn.example/doc.pdf"});
        assert_eq!(attachment_info(&remote, "user", "peer", None, "two").unwrap().1,
            "https://cdn.example/doc.pdf");
    }

    #[test]
    fn public_domain_overrides_lan_host_and_ingress_in_export() {
        let mut headers = HeaderMap::new();
        headers.insert(header::REFERER, HeaderValue::from_static("http://192.0.2.200:8095/"));
        headers.insert(header::HOST, HeaderValue::from_static("192.0.2.200:8095"));
        let uri: Uri = "/api/thread/peer/export".parse().unwrap();
        let prefix = Some("/api/hassio_ingress/abcdefgh");

        assert_eq!(
            download_base_with_public_domain(&headers, &uri, prefix, Some("  Ralo.Example.NET ")).as_deref(),
            Some("https://ralo.example.net")
        );
        assert_eq!(
            download_base_with_public_domain(&headers, &uri, prefix, Some("ralo.example.net")).as_deref(),
            Some("https://ralo.example.net")
        );

        let fallback = download_base(&headers, &uri, prefix);
        assert_eq!(fallback.as_deref(), Some("http://192.0.2.200:8095/api/hassio_ingress/abcdefgh"));
        for raw in [None, Some(""), Some("http://bad")] {
            assert_eq!(
                download_base_with_public_domain(&headers, &uri, prefix, raw),
                fallback,
                "expected fallback for {raw:?}"
            );
        }
    }
}
