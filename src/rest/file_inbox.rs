use std::{collections::HashMap, sync::Arc, time::Duration};

use axum::{Json, body::Bytes, extract::{Request, State}, http::{StatusCode, header::{self, HeaderMap, HeaderValue}}, response::{IntoResponse, Response}};
use serde_json::json;

use crate::zalo::{cursor::text, file_inbox::{Attachment, Error}, image_size};
use super::{App, error, m7_account, send};

const LOCAL_TIMEOUT: Duration = Duration::from_secs(30);
const IMAGE_CACHE_CONTROL: &str = "private, max-age=31536000, immutable";
const THUMB_FALLBACK_CACHE_CONTROL: &str = "private, no-cache";
const MEDIA_CACHE_CONTROL: &str = "private, max-age=3600";
const SMALL_THUMB_PASSTHROUGH_BYTES: u64 = 64 * 1024;
const MAX_IMAGE_THUMB_BYTES: u64 = 2 * 1024 * 1024;

fn file_view_timing_enabled() -> bool {
    crate::ha_ingress::env_enabled(std::env::var("ZALO_FILE_VIEW_TIMING").ok().as_deref())
        || crate::ha_ingress::env_enabled(std::env::var("RALO_FILE_VIEW_TIMING").ok().as_deref())
}

#[derive(Default)]
struct ViewTiming {
    enabled: bool,
    auth_us: u128,
    alias_us: u128,
    lookup_us: u128,
    hydrate_us: u128,
    open_us: u128,
    head_us: u128,
    thumb_us: u128,
    send_us: u128,
}

impl ViewTiming {
    fn new() -> Self {
        Self {
            enabled: file_view_timing_enabled(),
            ..Self::default()
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn log(
        &self,
        thread_kind: &str,
        thread_id: &str,
        msg_id: &str,
        thumb: bool,
        source: &str,
        status: StatusCode,
        bytes: u64,
        total_us: u128,
    ) {
        if !self.enabled {
            return;
        }
        eprintln!(
            "[file_view_timing] thread={thread_kind}:{thread_id} msg_id={msg_id} thumb={} source={source} status={} bytes={bytes} auth_ms={:.2} alias_ms={:.2} lookup_ms={:.2} hydrate_ms={:.2} open_ms={:.2} head_ms={:.2} thumb_ms={:.2} send_ms={:.2} total_ms={:.2}",
            u8::from(thumb),
            status.as_u16(),
            self.auth_us as f64 / 1000.0,
            self.alias_us as f64 / 1000.0,
            self.lookup_us as f64 / 1000.0,
            self.hydrate_us as f64 / 1000.0,
            self.open_us as f64 / 1000.0,
            self.head_us as f64 / 1000.0,
            self.thumb_us as f64 / 1000.0,
            self.send_us as f64 / 1000.0,
            total_us as f64 / 1000.0,
        );
    }
}

fn if_none_match(headers: &HeaderMap, etag: &str) -> bool {
    headers.get_all(header::IF_NONE_MATCH).iter().filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|t| t.trim().trim_start_matches("W/"))
        .any(|t| t == etag || t == "*")
}

fn not_modified_response(etag: &str, cache_control: &'static str) -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache_control));
    headers.insert(header::VARY, HeaderValue::from_static("Cookie"));
    if let Ok(val) = HeaderValue::from_str(etag) {
        headers.insert(header::ETAG, val);
    }
    (StatusCode::NOT_MODIFIED, headers).into_response()
}

fn serve_bytes_with_range(
    data: Vec<u8>,
    mime: &str,
    cache_control: &'static str,
    etag: Option<&str>,
    range_header: Option<&HeaderValue>,
) -> Response {
    let size = data.len();
    let mut headers = bytes_headers(mime, "inline");
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache_control));
    headers.insert(header::VARY, HeaderValue::from_static("Cookie"));
    if let Some(etag) = etag {
        if let Ok(val) = HeaderValue::from_str(etag) {
            headers.insert(header::ETAG, val);
        }
    }
    match range(range_header, size) {
        Ok(Some((first, last))) => {
            let body = Bytes::from(data).slice(first..=last);
            let len = body.len() as u64;
            headers.insert(header::CONTENT_RANGE, format!("bytes {first}-{last}/{size}").parse().unwrap());
            (StatusCode::PARTIAL_CONTENT, with_length(headers, len), body).into_response()
        }
        Ok(None) => {
            let len = size as u64;
            (with_length(headers, len), Bytes::from(data)).into_response()
        }
        Err(()) => (StatusCode::RANGE_NOT_SATISFIABLE, [(header::CONTENT_RANGE, format!("bytes */{size}"))]).into_response(),
    }
}

#[cfg(test)]
tokio::task_local! {
    static TEST_VIEW_OVERRIDE: (Duration, crate::calls::source::ZaloFileHttpPolicy);
}

struct Thread { kind: String, id: String }

impl Thread {
    fn parse(kind: &str, id: &str) -> Option<Self> {
        let kind = if kind.is_empty() { "user" } else { kind };
        (matches!(kind, "user" | "group") && !id.is_empty()).then(|| Self { kind: kind.into(), id: id.into() })
    }
}

fn query(request: &Request) -> HashMap<String, String> {
    reqwest::Url::parse(&format!("http://local.invalid/?{}", request.uri().query().unwrap_or(""))).unwrap()
        .query_pairs().into_owned().collect()
}

fn get<'a>(query: &'a HashMap<String, String>, key: &str) -> &'a str { query.get(key).map(String::as_str).unwrap_or("") }

fn resolve_thread_aliases(app: &App, kind: &str, id: &str) -> (String, Vec<String>) {
    if app.zalo.mode() == crate::accounts::SessionMode::Mobile {
        let id_kind = if kind == "group" {
            crate::mobile::id_map::IdKind::Group
        } else {
            crate::mobile::id_map::IdKind::User
        };
        let id_map = app.zalo.mobile.id_map();
        let canonical = id_map.canonical_id(id_kind, id);
        let mut aliases = id_map.alias_ids(id_kind, id);
        if aliases.is_empty() {
            aliases.push(id.to_owned());
        }
        let canonical = if canonical.is_empty() { id.to_owned() } else { canonical };
        (canonical, aliases)
    } else {
        (id.to_owned(), vec![id.to_owned()])
    }
}

async fn lookup(store: &Arc<crate::store::Store>, thread: Thread, id: &str) -> Result<Option<Attachment>, Response> {
    let store = store.clone();
    let id = id.to_owned();
    tokio::task::spawn_blocking(move || {
        let row = store.m7_attachment(&thread.kind, &thread.id, &id)?;
        let Some(message) = row else {
            return Ok::<Option<Attachment>, crate::store::Error>(None);
        };
        if store.zalo_ttl_expired_policy() == crate::store::ZaloTtlExpiredPolicy::Delete {
            let now = crate::auth::now();
            let healed = crate::ingress::heal(&message, store.uid());
            if crate::store::is_zalo_ttl_expired(&healed, now) {
                let _ = store.purge_expired_zalo_ttl_in_threads_if_enabled(
                    &thread.kind,
                    std::slice::from_ref(&thread.id),
                    now,
                );
                return Ok(None);
            }
        }
        let canonical_id = crate::store::first(&message, &["id", "client_id"]);
        Ok(Attachment::from_message(&thread.kind, &thread.id, &canonical_id, message))
    })
    .await.unwrap().map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"))
}

async fn lookup_many(store: &Arc<crate::store::Store>, kind: &str, aliases: Vec<String>, id: &str) -> Result<Option<Attachment>, Response> {
    let store = store.clone();
    let kind = kind.to_owned();
    let id = id.to_owned();
    tokio::task::spawn_blocking(move || {
        let row = store.m7_attachment_many(&kind, &aliases, &id)?;
        let Some((actual_thread, message)) = row else {
            return Ok::<Option<Attachment>, crate::store::Error>(None);
        };
        if store.zalo_ttl_expired_policy() == crate::store::ZaloTtlExpiredPolicy::Delete {
            let now = crate::auth::now();
            let healed = crate::ingress::heal(&message, store.uid());
            if crate::store::is_zalo_ttl_expired(&healed, now) {
                let _ = store.purge_expired_zalo_ttl_in_threads_if_enabled(&kind, &aliases, now);
                return Ok(None);
            }
        }
        let canonical_id = crate::store::first(&message, &["id", "client_id"]);
        Ok(Attachment::from_message(&kind, &actual_thread, &canonical_id, message))
    })
    .await.unwrap().map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"))
}

fn missing_keys() -> Response { send::bad("thieu thread_type/thread_id/msg_id") }

pub(super) async fn list(State(app): State<Arc<App>>, request: Request) -> Response {
    let (ingress, inbox) = match super::receive::local_store_and_inbox(&app, request.headers()) { Ok(value) => value, Err(error) => return error };
    let query = query(&request);
    let Some(thread) = Thread::parse(get(&query,"thread_type"), get(&query,"thread_id")) else { return send::bad("thieu thread_type/thread_id"); };
    let include_expired = super::receive::include_expired_param(&query);
    let (canonical, aliases) = resolve_thread_aliases(&app, &thread.kind, &thread.id);
    let response = tokio::task::spawn_blocking(move || {
        let policy = ingress.store.zalo_ttl_expired_policy();
        if policy == crate::store::ZaloTtlExpiredPolicy::Delete {
            let _ = ingress.store.purge_expired_zalo_ttl_in_threads_if_enabled(&thread.kind, &aliases, crate::auth::now());
        }
        let vis = crate::store::ExpiredVisibility {
            include_server_ttl: include_expired && policy == crate::store::ZaloTtlExpiredPolicy::Keep,
            include_ralo_deleted: include_expired,
        };
        let rows = ingress.store.m7_attachments_many_with_visibility(&thread.kind, &aliases, vis)?;
        let mut files = Vec::new();
        for (actual_thread, id, row) in rows {
            let expired = row["expired"] == true;
            let ralo_deleted = row["ralo_deleted"] == true;
            if let Some(file) = Attachment::from_message(&thread.kind, &actual_thread, &id, row) {
                let mut info = inbox.describe(&file);
                if info["status"] == "downloaded" || info["status"] == "failed" {
                    info["thread_id"] = json!(canonical);
                    if expired {
                        info["expired"] = json!(true);
                    }
                    if ralo_deleted {
                        info["ralo_deleted"] = json!(true);
                    }
                    files.push(info);
                }
            }
        }
        files.sort_by(|a,b| b["downloaded_at"].as_f64().unwrap_or(0.0).total_cmp(&a["downloaded_at"].as_f64().unwrap_or(0.0)));
        Ok::<_,crate::store::Error>(json!({"files":files,"thread_id":canonical,"type":thread.kind}))
    }).await.unwrap();
    match response {
        Ok(body) => Json(body).into_response(),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"),
    }
}

fn mime_for_name(name: &str) -> Option<&'static str> {
    Some(match name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => "image/jpeg", "png" => "image/png", "gif" => "image/gif", "webp" => "image/webp",
        "mp4" | "m4v" => "video/mp4", "webm" => "video/webm", "mov" => "video/quicktime",
        "mp3" => "audio/mpeg", "aac" => "audio/aac", "m4a" => "audio/mp4", "ogg" => "audio/ogg", "wav" => "audio/wav",
        _ => return None,
    })
}

fn canonical_media_mime<'a>(mime: &'a str, data: &[u8]) -> &'a str {
    if mime == "image/svg+xml" {
        return mime;
    }
    if mime.starts_with("image/") {
        if let Some(fmt) = image_size::format(data) {
            return match fmt {
                "jpg" => "image/jpeg",
                "png" => "image/png",
                "gif" => "image/gif",
                "webp" => "image/webp",
                "bmp" => "image/bmp",
                _ => mime,
            };
        }
        return match mime {
            "image/jpg" | "image/pjpeg" => "image/jpeg",
            "image/x-png" => "image/png",
            _ => mime,
        };
    }
    mime
}

fn range(header: Option<&HeaderValue>, size: usize) -> Result<Option<(usize,usize)>, ()> {
    let Some(spec) = header.and_then(|v| v.to_str().ok()).map(str::trim)
        .and_then(|s| s.split_once('=')).filter(|(unit, values)| unit.eq_ignore_ascii_case("bytes") && !values.contains(','))
        .and_then(|(_, values)| values.trim().split_once('-')) else { return Ok(None); };
    if size == 0 { return Ok(None); }
    let (first, last) = spec;
    if first.is_empty() {
        let Ok(n) = last.parse::<usize>() else { return Ok(None); };
        return if n == 0 { Err(()) } else { Ok(Some((size.saturating_sub(n), size - 1))) };
    }
    let Ok(first) = first.parse::<usize>() else { return Ok(None); };
    let last = if last.is_empty() { size - 1 } else {
        let Ok(last) = last.parse::<usize>() else { return Ok(None); };
        last.min(size - 1)
    };
    if first > last { Err(()) } else { Ok(Some((first,last))) }
}

fn bytes_headers(mime: &str, disposition: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, mime.parse().unwrap());
    headers.insert(header::CONTENT_DISPOSITION, disposition.parse().unwrap());
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers
}

fn media_processing_response() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [(header::RETRY_AFTER, "2"), (header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "error": "anh dang duoc may chu xu ly, vui long thu lai sau",
            "code": "media_processing",
            "retry_after_seconds": 2
        })),
    )
        .into_response()
}

fn view_upstream_error(err: Error) -> Response {
    match err {
        Error::Blocked => error(StatusCode::FORBIDDEN, &err.message()),
        Error::Timeout | Error::Upstream(408) => (
            StatusCode::GATEWAY_TIMEOUT,
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({"error": err.message()})),
        )
            .into_response(),
        Error::Upstream(202) => media_processing_response(),
        Error::Upstream(429) => (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, "2"), (header::CACHE_CONTROL, "no-store")],
            Json(json!({"error": err.message(), "retry_after_seconds": 2})),
        )
            .into_response(),
        Error::Upstream(410) => error(StatusCode::GONE, &err.message()),
        Error::Upstream(500..=599) | Error::Network | Error::Integrity | Error::Local => (
            StatusCode::BAD_GATEWAY,
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({"error": err.message()})),
        )
            .into_response(),
        Error::Upstream(_) => error(StatusCode::NOT_FOUND, &err.message()),
        Error::TooLarge => error(StatusCode::PAYLOAD_TOO_LARGE, &err.message()),
    }
}

#[allow(clippy::too_many_arguments)]
async fn serve_local_window(
    mut local: LocalWindow,
    inbox: &Arc<crate::zalo::file_inbox::FileInbox>,
    file: &Attachment,
    id: &str,
    want_thumb: bool,
    req_headers: &HeaderMap,
    range_header: Option<&HeaderValue>,
    timing: &mut ViewTiming,
    started: std::time::Instant,
) -> Response {
    let mime = mime_for_name(&file.name).unwrap_or(match file.message["kind"].as_str() { Some("photo") => "image/jpeg", Some("video") => "video/mp4", _ => "" });
    let mime = canonical_media_mime(mime, &local.head);
    if !["image/","audio/","video/"].iter().any(|prefix| mime.starts_with(prefix)) || mime == "image/svg+xml" {
        return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "khong phai anh/video/am thanh");
    }
    let is_image = mime.starts_with("image/");
    if is_image {
        let want_image_thumb = want_thumb && matches!(mime, "image/jpeg" | "image/png" | "image/webp" | "image/bmp");
        if !want_image_thumb && local.window.is_err() {
            let size = local.size;
            timing.log(&file.kind, &file.thread, id, want_thumb, "local_image_416", StatusCode::RANGE_NOT_SATISFIABLE, 0, started.elapsed().as_micros());
            return (StatusCode::RANGE_NOT_SATISFIABLE, [(header::CONTENT_RANGE, format!("bytes */{size}"))]).into_response();
        }
        let t_hash = std::time::Instant::now();
        let inbox_hash = inbox.clone();
        let key_hash = local.key.clone();
        let size_u64 = local.size as u64;
        let start_pos = local.start;
        let check_small = want_image_thumb
            && matches!(mime, "image/jpeg" | "image/webp")
            && size_u64 <= SMALL_THUMB_PASSTHROUGH_BYTES;
        let mut file_for_hash = local.file;
        let hash_res = tokio::task::spawn_blocking(move || -> (std::fs::File, Option<String>, bool) {
            use std::io::{Read, Seek, SeekFrom};
            let hash = inbox_hash.content_hash_for_file(&key_hash, &mut file_for_hash).ok();
            let mut already_small = false;
            if check_small && file_for_hash.seek(SeekFrom::Start(0)).is_ok() {
                let mut buf = Vec::with_capacity(size_u64 as usize);
                if file_for_hash.by_ref().take(SMALL_THUMB_PASSTHROUGH_BYTES).read_to_end(&mut buf).is_ok() {
                    let (w, h) = image_size::image_size(&buf);
                    already_small = w > 0 && h > 0 && w.max(h) <= crate::zalo::IMAGE_THUMB_MAX_EDGE;
                }
            }
            let _ = file_for_hash.seek(SeekFrom::Start(start_pos));
            (file_for_hash, hash, already_small)
        }).await;
        let (returned_file, content_hash, already_small) = match hash_res {
            Ok(value) => value,
            Err(_) => return error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"),
        };
        local.file = returned_file;
        timing.thumb_us += t_hash.elapsed().as_micros();

        if want_image_thumb && !already_small
            && let Some(ref hash) = content_hash
        {
            let thumb_etag = format!("\"t-{hash}\"");
            if range_header.is_none() && if_none_match(req_headers, &thumb_etag) {
                timing.log(&file.kind, &file.thread, id, want_thumb, "local_thumb_304", StatusCode::NOT_MODIFIED, 0, started.elapsed().as_micros());
                return not_modified_response(&thumb_etag, IMAGE_CACHE_CONTROL);
            }
            let t_thumb = std::time::Instant::now();
            let thumb_name = crate::zalo::file_inbox::thumb_file_name(&local.key, hash);
            let inbox_cached = inbox.clone();
            let cached_bytes = tokio::task::spawn_blocking(move || -> Option<Vec<u8>> {
                use std::io::Read;
                let (mut f, len) = inbox_cached.open_cached_thumb(&thumb_name).ok()?;
                if len > MAX_IMAGE_THUMB_BYTES { return None; }
                let mut buf = Vec::with_capacity(len as usize);
                f.read_to_end(&mut buf).ok()?;
                Some(buf)
            }).await.ok().flatten();

            let (thumb_data, source_tag) = if let Some(data) = cached_bytes {
                (Some(data), "local_thumb_hit")
            } else if let Ok(orig_clone) = local.file.try_clone() {
                let generated = inbox.ensure_image_thumb(&local.key, hash, orig_clone).await;
                let read_back = match generated {
                    Some((mut f, len)) if len <= MAX_IMAGE_THUMB_BYTES => {
                        tokio::task::spawn_blocking(move || -> Option<Vec<u8>> {
                            use std::io::Read;
                            let mut buf = Vec::with_capacity(len as usize);
                            f.read_to_end(&mut buf).ok()?;
                            Some(buf)
                        }).await.ok().flatten()
                    }
                    _ => None,
                };
                (read_back, "local_thumb_gen")
            } else {
                (None, "local_thumb_clone_fail")
            };
            timing.thumb_us += t_thumb.elapsed().as_micros();

            if let Some(data) = thumb_data {
                let t_send = std::time::Instant::now();
                let resp = serve_bytes_with_range(data, "image/jpeg", IMAGE_CACHE_CONTROL, Some(&thumb_etag), range_header);
                timing.send_us += t_send.elapsed().as_micros();
                let status = resp.status();
                let bytes_len = resp.headers().get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
                timing.log(&file.kind, &file.thread, id, want_thumb, source_tag, status, bytes_len, started.elapsed().as_micros());
                return resp;
            }
            // Không sinh được thumb (vd thiếu ffmpeg hoặc tệp lỗi): tua về đầu khoảng Range rồi trả ảnh gốc cục bộ.
            let _ = std::io::Seek::seek(&mut local.file, std::io::SeekFrom::Start(local.start));
        }

        let is_thumb_fallback = want_image_thumb && !already_small;
        let image_cache_control = if is_thumb_fallback {
            THUMB_FALLBACK_CACHE_CONTROL
        } else {
            IMAGE_CACHE_CONTROL
        };
        let full_etag = content_hash.as_deref().map(|hash| format!("\"f-{hash}\""));
        if let Some(ref etag) = full_etag
            && range_header.is_none()
            && if_none_match(req_headers, etag)
        {
            timing.log(&file.kind, &file.thread, id, want_thumb, "local_image_304", StatusCode::NOT_MODIFIED, 0, started.elapsed().as_micros());
            return not_modified_response(etag, image_cache_control);
        }
        let t_send = std::time::Instant::now();
        let size = local.size;
        let mut headers = bytes_headers(mime, "inline");
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(image_cache_control));
        headers.insert(header::VARY, HeaderValue::from_static("Cookie"));
        if let Some(ref etag) = full_etag
            && let Ok(val) = HeaderValue::from_str(etag)
        {
            headers.insert(header::ETAG, val);
        }
        let body = local_body(local.file, local.len);
        let resp = match local.window {
            Ok(Some((first, last))) => {
                headers.insert(header::CONTENT_RANGE, format!("bytes {first}-{last}/{size}").parse().unwrap());
                (StatusCode::PARTIAL_CONTENT, with_length(headers, local.len), body).into_response()
            }
            Ok(None) => (with_length(headers, local.len), body).into_response(),
            Err(()) => (StatusCode::RANGE_NOT_SATISFIABLE, [(header::CONTENT_RANGE, format!("bytes */{size}"))]).into_response(),
        };
        timing.send_us += t_send.elapsed().as_micros();
        let status = resp.status();
        let bytes_len = if status == StatusCode::RANGE_NOT_SATISFIABLE { 0 } else { local.len };
        let source_tag = if want_image_thumb && already_small {
            "local_small_image"
        } else if want_image_thumb {
            "local_thumb_fallback"
        } else {
            "local_image"
        };
        timing.log(&file.kind, &file.thread, id, want_thumb, source_tag, status, bytes_len, started.elapsed().as_micros());
        return resp;
    }
    let t_send = std::time::Instant::now();
    let size = local.size;
    let mut headers = bytes_headers(mime, "inline");
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(MEDIA_CACHE_CONTROL));
    headers.insert(header::VARY, HeaderValue::from_static("Cookie"));
    let body = local_body(local.file, local.len);
    let resp = match local.window {
        Ok(Some((first,last))) => {
            headers.insert(header::CONTENT_RANGE, format!("bytes {first}-{last}/{size}").parse().unwrap());
            (StatusCode::PARTIAL_CONTENT, with_length(headers, local.len), body).into_response()
        }
        Ok(None) => (with_length(headers, local.len), body).into_response(),
        Err(()) => (StatusCode::RANGE_NOT_SATISFIABLE, [(header::CONTENT_RANGE,format!("bytes */{size}"))]).into_response(),
    };
    timing.send_us += t_send.elapsed().as_micros();
    let status = resp.status();
    let bytes_len = if status == StatusCode::RANGE_NOT_SATISFIABLE { 0 } else { local.len };
    timing.log(&file.kind, &file.thread, id, want_thumb, "local_media", status, bytes_len, started.elapsed().as_micros());
    resp
}

pub(super) async fn view(State(app): State<Arc<App>>, request: Request) -> Response {
    let started = std::time::Instant::now();
    let mut timing = ViewTiming::new();
    let t_auth = std::time::Instant::now();
    let (ingress, inbox) = match super::receive::local_store_and_inbox(&app, request.headers()) { Ok(value) => value, Err(error) => return error };
    timing.auth_us = t_auth.elapsed().as_micros();
    let query = query(&request);
    let id = get(&query,"msg_id");
    let Some(thread) = Thread::parse(get(&query,"thread_type"), get(&query,"thread_id")).filter(|_| !id.is_empty()) else { return missing_keys(); };
    let t_alias = std::time::Instant::now();
    let (_, aliases) = resolve_thread_aliases(&app, &thread.kind, &thread.id);
    timing.alias_us = t_alias.elapsed().as_micros();
    let t_lookup = std::time::Instant::now();
    let file = match lookup_many(&ingress.store, &thread.kind, aliases, id).await { Ok(file) => file, Err(error) => return error };
    timing.lookup_us = t_lookup.elapsed().as_micros();
    let Some(file) = file else {
        timing.log(&thread.kind, &thread.id, id, get(&query,"thumb") == "1", "missing", StatusCode::NOT_FOUND, 0, started.elapsed().as_micros());
        return error(StatusCode::NOT_FOUND, "tin khong co anh/video de xem");
    };
    let want_thumb = get(&query,"thumb") == "1";
    let range_header = request.headers().get(header::RANGE).cloned();
    let is_video = file.message["kind"].as_str() == Some("video");
    let use_local = !(want_thumb && is_video && file.has_thumb());
    let defer_drive_hydrate = use_local && want_thumb && !is_video && file.has_thumb();
    if use_local {
        // Đọc ĐÚNG khoảng Range từ đĩa (không nạp cả tệp ≤150 MiB vào RAM cho mỗi yêu cầu tua video).
        // Thử mở cục bộ TRƯỚC khi chạm Drive để yêu cầu tệp đã có cục bộ không bị nghẽn hydrate_drive.
        let local = if defer_drive_hydrate {
            open_local_window_timed(&inbox, file.clone(), range_header.clone(), Some(&mut timing)).await
        } else {
            local_window_timed(&inbox, file.clone(), range_header.clone(), Some(&mut timing)).await
        };
        if let Some(local) = local {
            return serve_local_window(
                local,
                &inbox,
                &file,
                id,
                want_thumb,
                request.headers(),
                range_header.as_ref(),
                &mut timing,
                started,
            ).await;
        }
    }
    let source = file.view_url(want_thumb);
    if source.is_empty() {
        timing.log(&file.kind, &file.thread, id, want_thumb, "no_url", StatusCode::NOT_FOUND, 0, started.elapsed().as_micros());
        return error(StatusCode::NOT_FOUND, "tin khong co anh/video de xem");
    }
    #[cfg(test)]
    let (view_timeout, view_policy) = TEST_VIEW_OVERRIDE
        .try_with(|v| *v)
        .unwrap_or((LOCAL_TIMEOUT, crate::calls::source::ZaloFileHttpPolicy::default()));
    #[cfg(not(test))]
    let (view_timeout, view_policy) = (LOCAL_TIMEOUT, crate::calls::source::ZaloFileHttpPolicy::default());
    let fetched = match inbox.fetch_with_policy(source, range_header.clone(), view_timeout, view_policy).await {
        Ok(value) => value,
        Err(err) => {
            if defer_drive_hydrate
                && let Some(local) = hydrate_local_window_timed(&inbox, file.clone(), range_header.clone(), Some(&mut timing)).await
            {
                return serve_local_window(
                    local,
                    &inbox,
                    &file,
                    id,
                    want_thumb,
                    request.headers(),
                    range_header.as_ref(),
                    &mut timing,
                    started,
                ).await;
            }
            eprintln!("[file_view] thread={}:{} msg_id={} loi={}", file.kind, file.thread, id, err.message());
            let resp = view_upstream_error(err);
            timing.log(&file.kind, &file.thread, id, want_thumb, "remote_err", resp.status(), 0, started.elapsed().as_micros());
            return resp;
        }
    };
    if fetched.status == StatusCode::RANGE_NOT_SATISFIABLE {
        return (fetched.status, fetched.headers.get(header::CONTENT_RANGE).cloned().map(|value| [(header::CONTENT_RANGE,value)])
            .into_iter().flatten().collect::<HeaderMap>()).into_response();
    }
    let upstream = fetched.headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
    let raw_mime = upstream.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let mime = if matches!(raw_mime.as_str(), "" | "application/octet-stream" | "binary/octet-stream") {
        if want_thumb && file.has_thumb() {
            "image/jpeg"
        } else {
            mime_for_name(&file.name).unwrap_or(match file.message["kind"].as_str() { Some("photo") => "image/jpeg", Some("video") => "video/mp4", _ => "" })
        }
    } else { raw_mime.as_str() };
    let mime = canonical_media_mime(mime, &fetched.data);
    if !["image/","audio/","video/"].iter().any(|prefix| mime.starts_with(prefix)) || mime == "image/svg+xml" {
        return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "khong phai anh/video/am thanh");
    }
    let is_image = mime.starts_with("image/");
    let cache_control = if is_image { IMAGE_CACHE_CONTROL } else { MEDIA_CACHE_CONTROL };
    let remote_etag = (is_image && fetched.status == StatusCode::OK).then(|| {
        let tag = if want_thumb { "t" } else { "f" };
        format!("\"u-{tag}-{}\"", crate::zalo::file_inbox::sha256_bytes_prefix16(&fetched.data))
    });
    if let Some(ref etag) = remote_etag
        && range_header.is_none()
        && if_none_match(request.headers(), etag)
    {
        timing.log(&file.kind, &file.thread, id, want_thumb, "remote_image_304", StatusCode::NOT_MODIFIED, 0, started.elapsed().as_micros());
        return not_modified_response(etag, cache_control);
    }
    let t_send = std::time::Instant::now();
    let mut headers = bytes_headers(mime, "inline");
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache_control));
    headers.insert(header::VARY, HeaderValue::from_static("Cookie"));
    if let Some(ref etag) = remote_etag
        && let Ok(val) = HeaderValue::from_str(etag)
    {
        headers.insert(header::ETAG, val);
    }
    if let Some(value) = fetched.headers.get(header::CONTENT_RANGE) { headers.insert(header::CONTENT_RANGE, value.clone()); }
    let body_len = fetched.data.len() as u64;
    let resp = (fetched.status, headers, Bytes::from(fetched.data)).into_response();
    timing.send_us += t_send.elapsed().as_micros();
    timing.log(&file.kind, &file.thread, id, want_thumb, if is_image { "remote_image" } else { "remote_media" }, fetched.status, body_len, started.elapsed().as_micros());
    resp
}

async fn local(inbox: &Arc<crate::zalo::file_inbox::FileInbox>, file: Attachment) -> Option<Vec<u8>> {
    let inbox_first = inbox.clone();
    let file_first = file.clone();
    if let Ok(Ok(Ok(data))) = tokio::time::timeout(LOCAL_TIMEOUT, tokio::task::spawn_blocking(move || inbox_first.read(&file_first))).await {
        return Some(data);
    }
    inbox.hydrate_drive(&file).await;
    let inbox = inbox.clone();
    tokio::time::timeout(LOCAL_TIMEOUT, tokio::task::spawn_blocking(move || inbox.read(&file)))
        .await.ok()?.ok()?.ok()
}

/// Kết quả mở tệp cục bộ theo khoảng: KHÔNG đọc nội dung vào RAM. `file` đã đặt sẵn tại đầu khoảng, `len` = số byte của khoảng (0 khi 416);
/// `head` = ≤64 byte đầu để nhận dạng định dạng. Thân phản hồi dựng bằng [`local_body`] (phát theo luồng).
struct LocalWindow { size: usize, head: Vec<u8>, window: Result<Option<(usize,usize)>,()>, file: std::fs::File, len: u64, start: u64, key: String }

/// Cỡ một khối đọc khi phát tệp cục bộ: đỉnh RAM mỗi yêu cầu chỉ cỡ này, không phụ thuộc cỡ tệp hay khoảng Range.
const LOCAL_CHUNK: usize = 256 * 1024;

async fn open_local_window_once(
    inbox: &Arc<crate::zalo::file_inbox::FileInbox>,
    file: Attachment,
    range_header: Option<HeaderValue>,
) -> Option<(LocalWindow, u128, u128)> {
    let inbox = inbox.clone();
    tokio::time::timeout(LOCAL_TIMEOUT, tokio::task::spawn_blocking(move || -> Option<(LocalWindow, u128, u128)> {
        use std::io::{Read, Seek, SeekFrom};
        let t_open = std::time::Instant::now();
        let (mut opened, len, key) = inbox.open_local_with_key(&file).ok()?;
        let open_us = t_open.elapsed().as_micros();
        let t_head = std::time::Instant::now();
        let size = len as usize;
        let window = range(range_header.as_ref(), size);
        let (start, end) = match window { Ok(Some((first,last))) => (first, last + 1), Ok(None) => (0, size), Err(()) => (0, 0) };
        let mut head = vec![0u8; size.min(64)];
        opened.read_exact(&mut head).ok()?;
        opened.seek(SeekFrom::Start(start as u64)).ok()?;
        let head_us = t_head.elapsed().as_micros();
        Some((LocalWindow { size, head, window, file: opened, len: (end - start) as u64, start: start as u64, key }, open_us, head_us))
    })).await.ok()?.ok()?
}

async fn open_local_window_timed(
    inbox: &Arc<crate::zalo::file_inbox::FileInbox>,
    file: Attachment,
    range_header: Option<HeaderValue>,
    timing: Option<&mut ViewTiming>,
) -> Option<LocalWindow> {
    let (local, open_us, head_us) = open_local_window_once(inbox, file, range_header).await?;
    if let Some(t) = timing {
        t.open_us += open_us;
        t.head_us += head_us;
    }
    Some(local)
}

async fn hydrate_local_window_timed(
    inbox: &Arc<crate::zalo::file_inbox::FileInbox>,
    file: Attachment,
    range_header: Option<HeaderValue>,
    timing: Option<&mut ViewTiming>,
) -> Option<LocalWindow> {
    let t_hydrate = std::time::Instant::now();
    inbox.hydrate_drive(&file).await;
    let hydrate_us = t_hydrate.elapsed().as_micros();
    let res = open_local_window_once(inbox, file, range_header).await;
    if let Some(t) = timing {
        t.hydrate_us += hydrate_us;
        if let Some((_, open_us, head_us)) = &res {
            t.open_us += *open_us;
            t.head_us += *head_us;
        }
    }
    res.map(|(local, _, _)| local)
}

async fn local_window_timed(
    inbox: &Arc<crate::zalo::file_inbox::FileInbox>,
    file: Attachment,
    range_header: Option<HeaderValue>,
    mut timing: Option<&mut ViewTiming>,
) -> Option<LocalWindow> {
    if let Some(local) = open_local_window_timed(
        inbox,
        file.clone(),
        range_header.clone(),
        timing.as_deref_mut(),
    )
    .await
    {
        return Some(local);
    }
    hydrate_local_window_timed(inbox, file, range_header, timing).await
}

async fn local_window(inbox: &Arc<crate::zalo::file_inbox::FileInbox>, file: Attachment, range_header: Option<HeaderValue>) -> Option<LocalWindow> {
    local_window_timed(inbox, file, range_header, None).await
}

/// Phát `len` byte từ vị trí hiện tại của `file` theo từng khối [`LOCAL_CHUNK`]; mỗi khối đọc trong `spawn_blocking` (không chặn luồng async).
/// Tệp bị cắt ngắn giữa chừng thì luồng báo lỗi (kết nối bị đóng) chứ không gửi thiếu mà vẫn tuyên bố đủ Content-Length.
fn local_body(file: std::fs::File, len: u64) -> axum::body::Body {
    use std::io::Read;
    let stream = futures_util::stream::unfold(Some((file, len)), |state| async move {
        let (mut file, left) = state?;
        if left == 0 { return None; }
        let want = left.min(LOCAL_CHUNK as u64) as usize;
        let read = tokio::task::spawn_blocking(move || {
            let mut buf = vec![0u8; want];
            let result = file.read_exact(&mut buf).map(|()| buf);
            (file, result)
        }).await;
        match read {
            Ok((file, Ok(buf))) => Some((Ok(Bytes::from(buf)), Some((file, left - want as u64)))),
            Ok((_, Err(err))) => Some((Err(err), None)),
            Err(err) => Some((Err(std::io::Error::other(err)), None)),
        }
    });
    axum::body::Body::from_stream(stream)
}

fn with_length(mut headers: HeaderMap, len: u64) -> HeaderMap {
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    headers
}

fn absent_download(status: &str, id: &str, reason: &str) -> Response {
    let message = match status {
        "missing" | "downloaded" => "file da tai khong con o dia".into(),
        "failed" => format!("file tai ve that bai: {reason}"),
        _ => format!("file chua tai ve (msg {id})"),
    };
    let status = if status == "downloaded" { "missing" } else { status };
    (StatusCode::NOT_FOUND, Json(json!({"error":message,"status":status}))).into_response()
}

pub(super) async fn download(State(app): State<Arc<App>>, request: Request) -> Response {
    let (ingress, inbox) = match super::receive::local_store_and_inbox(&app, request.headers()) { Ok(value) => value, Err(error) => return error };
    let query = query(&request);
    let id = get(&query,"msg_id");
    let Some(thread) = Thread::parse(get(&query,"thread_type"), get(&query,"thread_id")).filter(|_| !id.is_empty()) else { return missing_keys(); };
    let (_, aliases) = resolve_thread_aliases(&app, &thread.kind, &thread.id);
    let file = match lookup_many(&ingress.store, &thread.kind, aliases, id).await { Ok(file) => file, Err(error) => return error };
    let Some(file) = file else { return absent_download("pending", id, ""); };
    let Some(local) = local_window(&inbox, file.clone(), request.headers().get(header::RANGE).cloned()).await else {
        let info = tokio::task::spawn_blocking(move || inbox.describe(&file)).await.unwrap();
        return absent_download(info["status"].as_str().unwrap(), id, info["error"].as_str().unwrap());
    };
    let ascii: String = file.name.chars().map(|ch| if ch.is_ascii_alphanumeric() || "._- ".contains(ch) { ch } else { '_' }).collect();
    let utf8 = percent_encoding::utf8_percent_encode(&file.name, percent_encoding::NON_ALPHANUMERIC);
    let disposition = format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{utf8}");
    let mut headers = bytes_headers(mime_for_name(&file.name).unwrap_or("application/octet-stream"), &disposition);
    let size = local.size;
    let body = local_body(local.file, local.len);
    match local.window {
        Ok(Some((first,last))) => {
            headers.insert(header::CONTENT_RANGE, format!("bytes {first}-{last}/{size}").parse().unwrap());
            (StatusCode::PARTIAL_CONTENT, with_length(headers, local.len), body).into_response()
        }
        Ok(None) => (with_length(headers, local.len), body).into_response(),
        Err(()) => (StatusCode::RANGE_NOT_SATISFIABLE, [(header::CONTENT_RANGE,format!("bytes */{size}"))]).into_response(),
    }
}

pub(super) async fn redownload(State(app): State<Arc<App>>, request: Request) -> Response {
    let (ingress, inbox) = match super::receive::local_store_and_inbox(&app, request.headers()) { Ok(value) => value, Err(error) => return error };
    let body = match send::body(request).await { Ok(body) => body, Err(error) => return error };
    let id = text(&body["msg_id"]);
    let Some(thread) = Thread::parse(&text(&body["thread_type"]), &text(&body["thread_id"])).filter(|_| !id.is_empty()) else { return missing_keys(); };
    let (_, aliases) = resolve_thread_aliases(&app, &thread.kind, &thread.id);
    let file = match lookup_many(&ingress.store, &thread.kind, aliases, &id).await { Ok(file) => file, Err(error) => return error };
    let Some(file) = file.filter(|file| !file.url.is_empty()) else { return error(StatusCode::NOT_FOUND, &format!("khong co URL goc de tai lai (msg {id})")); };
    let name = file.name.clone();
    match inbox.download(file).await {
        Ok(size) => Json(json!({"ok":true,"file_name":name,"size_bytes":size,"status":"downloaded"})).into_response(),
        Err(Error::Upstream(202)) => media_processing_response(),
        Err(err @ Error::Timeout) => error(StatusCode::GATEWAY_TIMEOUT, &err.message()),
        Err(err) => error(StatusCode::BAD_GATEWAY, &err.message()),
    }
}

pub(super) async fn forward(State(app): State<Arc<App>>, request: Request) -> Response {
    let receive = match m7_account::receiving(&app, &request) { Ok(value) => value, Err(error) => return error };
    let body = match send::body(request).await { Ok(body) => body, Err(error) => return error };
    let id = text(&body["msg_id"]);
    let src = Thread::parse(&text(&body["thread_type"]), &text(&body["thread_id"]));
    let dest = Thread::parse(&text(&body["to_thread_type"]), &text(&body["to_thread_id"]));
    let Some((src,dest)) = src.zip(dest).filter(|_| !id.is_empty()) else { return send::bad("thieu thread_id/msg_id/to_thread_id"); };
    let (explicit, had_explicit_ttl) = match send::explicit_ttl(&body) { Ok(v) => v, Err(err) => return err };
    let absent = || error(StatusCode::NOT_FOUND, &format!("tin khong co tep de chuyen tiep (msg {id})"));
    let file = match lookup(&receive.ingress.store, src, &id).await { Ok(Some(file)) => file, Ok(None) => return absent(), Err(error) => return error };
    let data = match local(&receive.file_inbox, file.clone()).await {
        Some(data) => data,
        None if file.view_url(false).is_empty() => return absent(),
        None => match receive.file_inbox.fetch_full(&file).await {
            Ok(data) => data,
            Err(Error::Upstream(202)) => return media_processing_response(),
            Err(err @ Error::Timeout) => return error(StatusCode::GATEWAY_TIMEOUT, &err.message()),
            Err(err) => return error(StatusCode::NOT_FOUND, &err.message()),
        },
    };
    let name = &file.name;
    let (wire_ttl, effective_ttl) = send::resolve_pc_send_ttl(
        &receive,
        dest.kind == "group",
        &dest.id,
        (explicit, had_explicit_ttl),
    )
    .await;
    let sent = tokio::time::timeout(Duration::from_secs(120), async {
        let chat = &receive.chat;
        if matches!(mime_for_name(name), Some("image/jpeg" | "image/png" | "image/webp"))
            && matches!(image_size::format(&data), Some("jpg" | "png" | "webp")) {
            let (width,height) = image_size::image_size(&data);
            return chat.send_photo(&dest.kind, &dest.id, name, mime_for_name(name).unwrap(), &data,
                json!({"width":width,"height":height,"ttl":wire_ttl})).await.map(|sent| (sent,"photo"));
        }
        if name.rsplit_once('.').is_some_and(|(_,ext)| matches!(ext.to_ascii_lowercase().as_str(), "mp4" | "mov" | "m4v" | "webm" | "mkv" | "3gp")) {
            let (params,thumb) = receive.file_inbox.probe_video(data.clone()).await;
            let size = |key: &str| crate::zalo::chat::integer(&params[key]).unwrap_or(0);
            if let Ok(sent) = chat.send_video_file(&dest.kind, &dest.id, name, &data, wire_ttl, "", size("width"), size("height"), size("duration"), thumb.as_deref()).await {
                return Ok((sent,"video"));
            }
        }
        chat.send_file(&dest.kind, &dest.id, name, &data, wire_ttl).await.map(|sent| (sent,"file"))
    }).await;
    let (sent, kind) = match sent {
        Ok(Ok(value)) => value, Ok(Err(err)) => return send::upstream_for_ttl(err, had_explicit_ttl),
        Err(_) => return error(StatusCode::BAD_GATEWAY,"het_thoi_gian_gui_tep"),
    };
    let client_id = sent.client_id;
    if let Err(error) = send::record_with_ttl(&receive, &dest.kind, &dest.id, sent, kind, name, name, effective_ttl.applied_ms).await { return error; }
    let mut resp = json!({"ok":true,"file_name":name,"size_bytes":data.len(),"client_id":client_id,
        "to_thread_id":dest.id,"to_thread_type":dest.kind});
    send::attach_effective_ttl_fields(&mut resp, effective_ttl, dest.kind == "group");
    Json(resp).into_response()
}

#[cfg(test)]
mod tests {
    use std::{os::unix::fs::symlink, sync::atomic::{AtomicUsize, Ordering}};

    use axum::{Router, body::{Body, to_bytes}, http::Request as HttpRequest, response::Redirect, routing::{get, post}};
    use tower::ServiceExt;

    use super::*;
    use crate::{accounts::Accounts, rest::{router_with_endpoints, tests::{login_ok, send}}, storage::write_private_atomic,
        test_support::{FakeZalo, Fixture}, zalo::http::ZaloEndpoints};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x02\0\0\0\x02";

    async fn bytes(app: &Router, uri: &str, cookie: &str, range: &str) -> (StatusCode, HeaderMap, Bytes) {
        let request = HttpRequest::builder().uri(uri).header(header::COOKIE,cookie).header(header::RANGE,range).body(Body::empty()).unwrap();
        let (parts, body) = app.clone().oneshot(request).await.unwrap().into_parts();
        (parts.status, parts.headers, to_bytes(body, 4096).await.unwrap())
    }

    #[tokio::test]
    async fn stored_attachments_are_scoped_downloadable_and_forwardable_with_safe_local_and_remote_paths() {
        let hits = Arc::new(AtomicUsize::new(0));
        let fake = FakeZalo::spawn(Router::new()
            .route("/msg/", get(|headers:HeaderMap| async move {
                let data = if headers[header::COOKIE] == "zpw_sek=fake-two" {
                    json!({"msgs":[{"uidFrom":"peer","idTo":"two","msgId":"automatic","msgType":"share.file",
                        "content":{"title":"automatic.txt","href":format!("http://{}/asset", headers[header::HOST].to_str().unwrap()),
                            "params":{"fileSize":9}}}]})
                } else { json!({}) };
                Json(json!({"error_code":0,"data":data}))
            }))
            .route("/asset", get(|headers:HeaderMap| async move {
                assert_eq!(headers[header::COOKIE], "zpw_sek=fake-two");
                b"fake data".as_slice()
            }))
            .route("/asset.png", get(|headers:HeaderMap| async move {
                assert_eq!(headers[header::COOKIE], "zpw_sek=fake-two");
                if headers.get(header::RANGE).is_some_and(|h| h == "bytes=0-7") {
                    (StatusCode::PARTIAL_CONTENT, [(header::CONTENT_TYPE,"image/png"), (header::CONTENT_RANGE,"bytes 0-7/24")], &PNG[..8]).into_response()
                } else { ([(header::CONTENT_TYPE, "image/png")], PNG).into_response() }
            }))
            .route("/redirect", get(|| async { Redirect::temporary("/redirect-target") }))
            .route("/expired.png", get(|| async { (StatusCode::GONE, "het han") }))
            .route("/redirect-target", get({ let hits=hits.clone(); move || { let hits=hits.clone(); async move {
                hits.fetch_add(1, Ordering::Relaxed);
                "unexpected"
            }}}))
            .route("/api/conv/autodelete/getConvers", get(|| async { Json(json!({"error_code":0,"data":{"convers":[]}})) }))
            .route("/api/group/sendpt", post(|headers:HeaderMap, body:Bytes| async move {
                assert_eq!(headers[header::COOKIE], "zpw_sek=fake-two");
                assert!(body.windows(b"fake.png".len()).any(|slice| slice == b"fake.png"));
                assert!(body.windows(PNG.len()).any(|slice| slice == PNG));
                Json(json!({"error_code":0,"data":{"msgId":"forwarded-fake"}}))
            }))).await;
        let root = Fixture::new();
        let second = Accounts::open(&root.0,None).prepare_additional("two").unwrap();
        for (dir, uid) in [(&root.0,"one"), (&second,"two")] {
            let data = json!({"uid":uid,"zpw_sek":format!("fake-{uid}"),"client":"pc","device_id":"fake-device",
                "zpw_enk":"MDEyMzQ1Njc4OWFiY2RlZg==","poll_msg_urls":[format!("http://{}/msg",fake.addr)]});
            write_private_atomic(&dir.join("session.json"), data.to_string().as_bytes()).unwrap();
        }
        let store = crate::store::Store::open(&second,"two").unwrap();
        let uploads_dir = second.join("uploads");
        std::fs::create_dir_all(&uploads_dir).unwrap();
        std::fs::write(uploads_dir.join("camera_upload.png"), PNG).unwrap();
        let base = format!("http://{}",fake.addr);
        for (id, kind, name, url, size) in [
            ("doc","file","fake-tệp.txt",format!("{base}/asset"),9),
            ("picture","photo","fake.png",format!("{base}/asset.png"),PNG.len()),
            ("expired","photo","expired.png",format!("{base}/expired.png"),7),
            ("redirect","file","redirect.bin",format!("{base}/redirect"),1),
            ("blocked","file","blocked.bin","http://169.254.169.254/fake".into(),1),
        ] {
            assert!(store.record("user","peer",&json!({"id":id,"global_msg_id":format!("global-{id}"),
                "kind":kind,"file_name":name,"file_url":url,"file_size":size})).unwrap());
        }
        assert!(store.record("user","peer",&json!({"id":"self-no-url","global_msg_id":"global-self-no-url",
            "kind":"photo","is_self":true,"direction":"out","file_name":"camera.jpg","file_url":serde_json::Value::Null,"file_size":100})).unwrap());
        assert!(store.record("user","peer",&json!({"id":"self-upload","global_msg_id":"global-self-upload",
            "kind":"photo","is_self":true,"direction":"out","file_name":"camera_upload.png","file_url":serde_json::Value::Null,"file_size":PNG.len()})).unwrap());
        drop(store);
        let app = router_with_endpoints(root.config(&[("ZALO_PC_WS","0")]).unwrap(), ZaloEndpoints::loopback(fake.addr));
        let cookie = login_ok(&app).await;
        let automatic = "/api/file/download?thread_id=peer&msg_id=automatic&account=two";
        tokio::time::timeout(Duration::from_secs(5),async {
            loop {
                let (code,_,body) = bytes(&app,automatic,&cookie,"").await;
                if code == 200 { assert_eq!(body,"fake data"); break; }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        let params = "thread_id=peer&msg_id=doc";
        for (method, route) in [("GET","list"),("GET","view"),("GET","download"),("POST","forward"),("POST","redownload")] {
            let path = format!("/api/file/{route}?{params}");
            assert_eq!(send(&app,method,&path,"","{}").await.0,401);
            assert_eq!(send(&app,method,&format!("{path}&account=unknown"),&cookie,"{}").await.0,404);
        }
        let redownload = "/api/file/redownload?account=two";
        assert_eq!(send(&app,"POST","/api/file/redownload?account=one",&cookie,r#"{"thread_id":"peer","msg_id":"doc"}"#).await.0,404);
        for msg_id in ["../fake-outside.txt", "/session.json"] {
            let body = json!({"thread_id":"peer","msg_id":msg_id,"url":format!("{base}/asset"),"path":msg_id});
            assert_eq!(send(&app,"POST",redownload,&cookie,body.to_string()).await.0,404);
        }
        let (code,_, downloaded) = send(&app,"POST",redownload,&cookie,r#"{"thread_id":"peer","msg_id":"doc","path":"../../fake-out"}"#).await;
        assert_eq!((code,downloaded.clone()),(200,json!({"ok":true,"file_name":"fake-tệp.txt","size_bytes":9,"status":"downloaded"})));
        let (code,_,list) = send(&app,"GET","/api/file/list?thread_id=peer&account=two",&cookie,"").await;
        assert_eq!(code,200);
        assert!(list["files"].as_array().unwrap().iter().any(|file| file["msg_id"] == "doc"));
        assert!(list["files"].as_array().unwrap().iter().all(|file| file.get("local_path").is_none()));
        assert_eq!(send(&app,"GET","/api/file/list?thread_id=peer&account=one",&cookie,"").await.2["files"],json!([]));

        let local = format!("/api/file/download?{params}&account=two");
        let (code,headers,data) = bytes(&app,&local,&cookie,"bytes=0-3").await;
        assert_eq!(code,206);
        assert_eq!(headers[header::CONTENT_RANGE],"bytes 0-3/9");
        assert!(headers[header::CONTENT_DISPOSITION].to_str().unwrap().contains("filename*=UTF-8''"));
        assert_eq!(data,"fake");
        let download_headers = json!({"status":code.as_u16(),"content_type":headers[header::CONTENT_TYPE].to_str().unwrap(),
            "content_range":headers[header::CONTENT_RANGE].to_str().unwrap(),"disposition":headers[header::CONTENT_DISPOSITION].to_str().unwrap()});
        assert_eq!(bytes(&app,"/api/file/download?thread_id=peer&msg_id=global-doc&account=two",&cookie,"").await.2,"fake data");
        assert_eq!(bytes(&app,&local,&cookie,"bytes=-4").await.2,"data");
        assert_eq!(bytes(&app,&local,&cookie,"bytes=9-").await.0,416);
        assert_eq!(send(&app,"GET",&format!("/api/file/download?{params}&account=one"),&cookie,"").await.0,404);
        assert_eq!(send(&app,"GET",&format!("/api/file/download?{params}&account=two&thread_type=group"),&cookie,"").await.0,404);
        let path = "/api/file/view?thread_id=peer&msg_id=picture&account=two";
        let (code,headers,data) = bytes(&app,path,&cookie,"bytes=0-7").await;
        assert_eq!(code,206);
        assert_eq!(headers[header::CONTENT_DISPOSITION],"inline");
        assert_eq!(data,&PNG[..8]);
        assert_eq!(send(&app,"GET","/api/file/view?thread_id=peer&msg_id=picture&account=one",&cookie,"").await.0,404);
        assert_eq!(send(&app,"GET","/api/file/view?thread_id=peer&msg_id=redirect&account=two",&cookie,"").await.0,404);
        assert_eq!(send(&app,"GET","/api/file/view?thread_id=peer&msg_id=expired&account=two",&cookie,"").await.0,410);
        assert_eq!(send(&app,"GET","/api/file/view?thread_id=peer&msg_id=blocked&account=two",&cookie,"").await.0,403);
        assert_eq!(send(&app,"GET","/api/file/view?thread_id=peer&msg_id=self-no-url&account=two",&cookie,"").await.0,404);
        // Tên tệp trong tin do người gửi đặt: không được dùng nó để đọc tệp bất kỳ trong thư mục cục bộ.
        assert_eq!(bytes(&app,"/api/file/view?thread_id=peer&msg_id=self-upload&account=two",&cookie,"").await.0,404);
        assert_eq!(send(&app,"POST","/api/thread/peer/seen","","{}").await.0,401);

        let forward = r#"{"thread_id":"peer","msg_id":"picture","to_thread_type":"group","to_thread_id":"dest"}"#;
        assert_eq!(send(&app,"POST","/api/file/forward?account=one",&cookie,forward).await.0,404);
        let (code,_,body) = send(&app,"POST","/api/file/forward?account=two",&cookie,forward).await;
        assert_eq!(code,200);
        assert_eq!(body["file_name"],"fake.png");
        assert_eq!(body["to_thread_id"],"dest");
        let snapshot = json!({"redownload":downloaded,
            "list":list,"forward":body,"download":download_headers});
        std::fs::create_dir_all("target").unwrap();
        std::fs::write("target/m7-file-contract.json", snapshot.to_string()).unwrap();
        assert_eq!(send(&app,"POST",redownload,&cookie,r#"{"thread_id":"peer","msg_id":"redirect"}"#).await.0,502);
        assert_eq!(hits.load(Ordering::Relaxed),0);
        assert_eq!(send(&app,"POST",redownload,&cookie,r#"{"thread_id":"peer","msg_id":"blocked"}"#).await.0,502);

        let store = crate::store::Store::open(&second,"two").unwrap();
        store.change_message("user","peer",&json!({"globalMsgId":"picture"}),false).unwrap();
        assert_eq!(send(&app,"GET",path,&cookie,"").await.0,404);
        assert_eq!(send(&app,"POST","/api/file/forward?account=two",&cookie,forward).await.0,404);

        let cache = std::fs::read_dir(&second).unwrap().map(Result::unwrap)
            .find(|entry| entry.file_name().to_string_lossy().starts_with("m7-downloads-")).unwrap().path();
        let doc_key = crate::auth::digest(&json!(["user","peer","doc",format!("{base}/asset")]).to_string());
        let stored = cache.join(doc_key);
        let outside = root.0.join("fake-outside.txt");
        std::fs::write(&outside,b"not an attachment").unwrap();
        std::fs::remove_file(&stored).unwrap();
        symlink(&outside,&stored).unwrap();
        let (code,_,body) = send(&app,"GET",&local,&cookie,"").await;
        assert_eq!(code,404);
        assert_eq!(body["status"],"missing");
        assert_eq!(send(&app,"POST",redownload,&cookie,r#"{"thread_id":"peer","msg_id":"doc"}"#).await.0,502);
        assert_eq!(std::fs::read(outside).unwrap(),b"not an attachment");
        assert!(send(&app,"GET","/api/file/list?thread_id=peer&account=two",&cookie,"").await.2["files"]
            .as_array().unwrap().iter().all(|file| file["msg_id"] != "doc"));
    }

    #[tokio::test]
    async fn group_video_view_and_thumb_from_real_sample_raw_json() {
        const VIDEO_BYTES: &[u8] = b"0123456789abcdef";
        const JPG_BYTES: &[u8] = b"\xff\xd8\xff\xe0fakejpg";
        let fake = FakeZalo::spawn(Router::new()
            .route("/video1", get(|headers: HeaderMap| async move {
                assert_eq!(headers[header::COOKIE], "zpw_sek=fake-two");
                if headers.get(header::RANGE).and_then(|v| v.to_str().ok()) == Some("bytes=0-3") {
                    (StatusCode::PARTIAL_CONTENT,
                     [(header::CONTENT_TYPE, "application/octet-stream"), (header::CONTENT_RANGE, "bytes 0-3/16")],
                     &VIDEO_BYTES[..4]).into_response()
                } else {
                    ([(header::CONTENT_TYPE, "application/octet-stream")], VIDEO_BYTES).into_response()
                }
            }))
            .route("/thumb1", get(|headers: HeaderMap| async move {
                assert_eq!(headers[header::COOKIE], "zpw_sek=fake-two");
                ([(header::CONTENT_TYPE, "application/octet-stream")], JPG_BYTES).into_response()
            }))
            .route("/video2", get(|headers: HeaderMap| async move {
                assert_eq!(headers[header::COOKIE], "zpw_sek=fake-two");
                ([(header::CONTENT_TYPE, "video/mp4")], VIDEO_BYTES).into_response()
            }))
            .route("/err503", get(|| async { (StatusCode::SERVICE_UNAVAILABLE, "tam loi") }))).await;

        let root = Fixture::new();
        let second = Accounts::open(&root.0, None).prepare_additional("two").unwrap();
        for (dir, uid) in [(&root.0, "one"), (&second, "two")] {
            let data = json!({"uid":uid,"zpw_sek":format!("fake-{uid}"),"client":"pc","device_id":"fake-device",
                "zpw_enk":"MDEyMzQ1Njc4OWFiY2RlZg=="});
            write_private_atomic(&dir.join("session.json"), data.to_string().as_bytes()).unwrap();
        }
        let base = format!("http://{}", fake.addr);
        let thread = "7500000000000006113";
        let store = crate::store::Store::open(&second, "two").unwrap();
        assert!(store.record("group", thread, &json!({
            "id": "8525926446307",
            "client_id": "1795569023013",
            "global_msg_id": "",
            "kind": "video",
            "direction": "in",
            "is_self": false,
            "file_name": "🔔 Phát hiện chuyển động!",
            "file_ext": "",
            "file_size": 16,
            "file_url": format!("{base}/video1"),
            "raw": {
                "msgId": "8525926446307",
                "cliMsgId": "1795569023013",
                "msgType": "chat.video.msg",
                "content": {
                    "href": format!("{base}/video1"),
                    "thumb": format!("{base}/thumb1"),
                    "title": "🔔 Phát hiện chuyển động!"
                }
            }
        })).unwrap());
        assert!(store.record("group", thread, &json!({
            "id": "8533300531212",
            "client_id": "1795735224819",
            "global_msg_id": "",
            "kind": "video",
            "direction": "in",
            "is_self": false,
            "file_name": "🔔 Phát hiện chuyển động!",
            "file_ext": "",
            "file_size": 16,
            "file_url": serde_json::Value::Null,
            "thumb_url": format!("{base}/thumb1"),
            "raw": {
                "msgId": "8533300531212",
                "cliMsgId": "1795735224819",
                "msgType": "chat.video.msg",
                "content": {
                    "href": format!("{base}/video2"),
                    "thumb": format!("{base}/thumb1"),
                    "title": "🔔 Phát hiện chuyển động!"
                }
            }
        })).unwrap());
        assert!(store.record("group", thread, &json!({
            "id": "vid503",
            "kind": "video",
            "file_name": "loi.mp4",
            "file_url": format!("{base}/err503")
        })).unwrap());
        drop(store);

        let app = router_with_endpoints(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(fake.addr));
        let cookie = login_ok(&app).await;

        let (code, headers, data) = bytes(&app, &format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=8525926446307&account=two"), &cookie, "bytes=0-3").await;
        assert_eq!(code, 206);
        assert_eq!(headers[header::CONTENT_TYPE], "video/mp4");
        assert_eq!(data.as_ref(), &VIDEO_BYTES[..4]);

        let (code, headers, data) = bytes(&app, &format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=8525926446307&thumb=1&account=two"), &cookie, "").await;
        assert_eq!(code, 200);
        assert_eq!(headers[header::CONTENT_TYPE], "image/jpeg");
        assert_eq!(data.as_ref(), JPG_BYTES);

        let (code, headers, data) = bytes(&app, &format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=1795569023013&account=two"), &cookie, "").await;
        assert_eq!(code, 200);
        assert_eq!(headers[header::CONTENT_TYPE], "video/mp4");
        assert_eq!(data.as_ref(), VIDEO_BYTES);

        let (code, headers, data) = bytes(&app, &format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=8533300531212&account=two"), &cookie, "").await;
        assert_eq!(code, 200);
        assert_eq!(headers[header::CONTENT_TYPE], "video/mp4");
        assert_eq!(data.as_ref(), VIDEO_BYTES);

        assert_eq!(send(&app, "GET", &format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=vid503&account=two"), &cookie, "").await.0, 502);
    }

    #[tokio::test]
    async fn file_view_slow_first_byte_3_5s_succeeds_and_always_hang_returns_504() {
        let fake = FakeZalo::spawn(Router::new()
            .route("/slow35", get(|| async {
                tokio::time::sleep(Duration::from_millis(3500)).await;
                ([(header::CONTENT_TYPE, "video/mp4")], b"slow-video".as_slice()).into_response()
            }))
            .route("/hang", get(|| async {
                std::future::pending::<axum::response::Response>().await
            }))).await;

        let root = Fixture::new();
        let second = Accounts::open(&root.0, None).prepare_additional("two").unwrap();
        for (dir, uid) in [(&root.0, "one"), (&second, "two")] {
            let data = json!({"uid":uid,"zpw_sek":format!("fake-{uid}"),"client":"pc","device_id":"fake-device",
                "zpw_enk":"MDEyMzQ1Njc4OWFiY2RlZg=="});
            write_private_atomic(&dir.join("session.json"), data.to_string().as_bytes()).unwrap();
        }
        let base = format!("http://{}", fake.addr);
        let thread = "7500000000000006113";
        let store = crate::store::Store::open(&second, "two").unwrap();
        assert!(store.record("group", thread, &json!({
            "id": "vid-slow35",
            "kind": "video",
            "file_name": "slow.mp4",
            "file_url": format!("{base}/slow35")
        })).unwrap());
        assert!(store.record("group", thread, &json!({
            "id": "vid-hang",
            "kind": "video",
            "file_name": "hang.mp4",
            "file_url": format!("{base}/hang")
        })).unwrap());
        drop(store);

        let app = router_with_endpoints(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(fake.addr));
        let cookie = login_ok(&app).await;

        let (code, headers, data) = bytes(
            &app,
            &format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=vid-slow35&account=two"),
            &cookie,
            "",
        ).await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "video/mp4");
        assert_eq!(data.as_ref(), b"slow-video");

        let fast_fail_policy = crate::calls::source::ZaloFileHttpPolicy {
            connect_timeout: Duration::from_millis(500),
            first_byte_timeout: Duration::from_millis(80),
            chunk_read_timeout: Duration::from_millis(80),
            max_retries: 2,
            backoff_base: Duration::from_millis(15),
        };
        let (hang_code, _, hang_body) = TEST_VIEW_OVERRIDE.scope((Duration::from_secs(5), fast_fail_policy), async {
            send(&app, "GET", &format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=vid-hang&account=two"), &cookie, "").await
        }).await;
        assert_eq!(hang_code, 504);
        assert_eq!(hang_body["error"], "may chu phan hoi cham (het gio)");
    }

    #[tokio::test]
    async fn file_view_retries_when_first_connection_hangs_and_second_responds() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::{TcpListener, TcpStream};

        async fn read_headers(stream: &mut TcpStream) -> bool {
            let mut buf = Vec::with_capacity(512);
            let mut tmp = [0u8; 256];
            loop {
                match stream.read(&mut tmp).await {
                    Ok(0) | Err(_) => return false,
                    Ok(n) => {
                        buf.extend_from_slice(&tmp[..n]);
                        if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() >= 8192 {
                            return true;
                        }
                    }
                }
            }
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = hits.clone();
        let server = tokio::spawn(async move {
            let mut held = Vec::new();
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { break; };
                let idx = hits_srv.fetch_add(1, Ordering::SeqCst);
                if idx == 0 {
                    let _ = read_headers(&mut stream).await;
                    held.push(stream);
                } else if read_headers(&mut stream).await {
                    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: 10\r\nConnection: close\r\n\r\nretry-good").await;
                    let _ = stream.flush().await;
                }
            }
        });

        let root = Fixture::new();
        let second = Accounts::open(&root.0, None).prepare_additional("two").unwrap();
        for (dir, uid) in [(&root.0, "one"), (&second, "two")] {
            let data = json!({"uid":uid,"zpw_sek":format!("fake-{uid}"),"client":"pc","device_id":"fake-device",
                "zpw_enk":"MDEyMzQ1Njc4OWFiY2RlZg=="});
            write_private_atomic(&dir.join("session.json"), data.to_string().as_bytes()).unwrap();
        }
        let thread = "7500000000000006113";
        let store = crate::store::Store::open(&second, "two").unwrap();
        assert!(store.record("group", thread, &json!({
            "id": "vid-retry",
            "kind": "video",
            "file_name": "retry.mp4",
            "file_url": format!("http://{addr}/retry-video")
        })).unwrap());
        drop(store);

        let app = router_with_endpoints(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(addr));
        let cookie = login_ok(&app).await;
        let policy = crate::calls::source::ZaloFileHttpPolicy {
            connect_timeout: Duration::from_millis(500),
            first_byte_timeout: Duration::from_millis(120),
            chunk_read_timeout: Duration::from_millis(200),
            max_retries: 2,
            backoff_base: Duration::from_millis(20),
        };
        let (code, headers, data) = TEST_VIEW_OVERRIDE.scope((Duration::from_secs(5), policy), async {
            bytes(&app, &format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=vid-retry&account=two"), &cookie, "").await
        }).await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "video/mp4");
        assert_eq!(data.as_ref(), b"retry-good");
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        server.abort();
    }

    #[tokio::test]
    async fn file_view_retries_http_202_until_200_and_returns_503_when_always_202() {
        let ok_hits = Arc::new(AtomicUsize::new(0));
        let forever_hits = Arc::new(AtomicUsize::new(0));
        let fake = FakeZalo::spawn(Router::new()
            .route("/thumb-202-then-200", get({
                let ok_hits = ok_hits.clone();
                move || {
                    let ok_hits = ok_hits.clone();
                    async move {
                        let n = ok_hits.fetch_add(1, Ordering::SeqCst);
                        if n < 2 {
                            StatusCode::ACCEPTED.into_response()
                        } else {
                            ([(header::CONTENT_TYPE, "image/png")], PNG).into_response()
                        }
                    }
                }
            }))
            .route("/thumb-always-202", get({
                let forever_hits = forever_hits.clone();
                move || {
                    let forever_hits = forever_hits.clone();
                    async move {
                        forever_hits.fetch_add(1, Ordering::SeqCst);
                        StatusCode::ACCEPTED
                    }
                }
            }))
            .route("/photo-429", get(|| async { StatusCode::TOO_MANY_REQUESTS }))).await;

        let root = Fixture::new();
        let second = Accounts::open(&root.0, None).prepare_additional("two").unwrap();
        for (dir, uid) in [(&root.0, "one"), (&second, "two")] {
            let data = json!({"uid":uid,"zpw_sek":format!("fake-{uid}"),"client":"pc","device_id":"fake-device",
                "zpw_enk":"MDEyMzQ1Njc4OWFiY2RlZg=="});
            write_private_atomic(&dir.join("session.json"), data.to_string().as_bytes()).unwrap();
        }
        let base = format!("http://{}", fake.addr);
        let thread = "7500000000000006113";
        let store = crate::store::Store::open(&second, "two").unwrap();
        for (id, name, file_url, thumb_url) in [
            ("photo-202-ok", "ok.png", format!("{base}/thumb-202-then-200"), format!("{base}/thumb-202-then-200")),
            ("photo-202-forever", "forever.png", format!("{base}/thumb-always-202"), format!("{base}/thumb-always-202")),
            ("photo-429", "rate.png", format!("{base}/photo-429"), format!("{base}/photo-429")),
        ] {
            assert!(store.record("group", thread, &json!({
                "id": id,
                "kind": "photo",
                "file_name": name,
                "file_url": file_url,
                "thumb_url": thumb_url,
            })).unwrap());
        }
        drop(store);

        let app = router_with_endpoints(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(fake.addr));
        let cookie = login_ok(&app).await;
        let policy = crate::calls::source::ZaloFileHttpPolicy {
            connect_timeout: Duration::from_secs(2),
            first_byte_timeout: Duration::from_secs(2),
            chunk_read_timeout: Duration::from_secs(2),
            max_retries: 2,
            backoff_base: Duration::from_millis(15),
        };

        let (code, headers, data) = TEST_VIEW_OVERRIDE.scope((Duration::from_secs(5), policy), async {
            bytes(
                &app,
                &format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=photo-202-ok&thumb=1&account=two"),
                &cookie,
                "",
            ).await
        }).await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "image/png");
        assert_eq!(data.as_ref(), PNG);
        assert_eq!(ok_hits.load(Ordering::SeqCst), 3);

        let (code, headers, body) = TEST_VIEW_OVERRIDE.scope((Duration::from_secs(5), policy), async {
            send(
                &app,
                "GET",
                &format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=photo-202-forever&thumb=1&account=two"),
                &cookie,
                "",
            ).await
        }).await;
        assert_eq!(code, 503);
        assert_eq!(headers[header::RETRY_AFTER], "2");
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        assert_eq!(body["code"], "media_processing");
        assert_eq!(body["retry_after_seconds"], 2);
        assert_eq!(forever_hits.load(Ordering::SeqCst), 4);

        let (code, headers, _body) = TEST_VIEW_OVERRIDE.scope((Duration::from_secs(5), policy), async {
            send(
                &app,
                "GET",
                &format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=photo-429&account=two"),
                &cookie,
                "",
            ).await
        }).await;
        assert_eq!(code, 429);
        assert_eq!(headers[header::RETRY_AFTER], "2");
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    }

    #[test]
    fn canonical_media_mime_normalizes_nonstandard_image_jpg_for_webkit() {
        assert_eq!(canonical_media_mime("image/jpg", b"\xff\xd8\xff\xe0JFIF"), "image/jpeg");
        assert_eq!(canonical_media_mime("image/jpg", b""), "image/jpeg");
        assert_eq!(canonical_media_mime("image/pjpeg", b""), "image/jpeg");
        assert_eq!(canonical_media_mime("image/x-png", b""), "image/png");
        assert_eq!(canonical_media_mime("image/jpg", b"RIFF\0\0\0\0WEBP"), "image/webp");
        assert_eq!(canonical_media_mime("image/svg+xml", b"<svg/>"), "image/svg+xml");
        assert_eq!(canonical_media_mime("video/mp4", b"ftyp"), "video/mp4");
    }

    /// Tệp cục bộ phải được phát theo luồng (nhiều khung, có Content-Length) chứ không nạp cả khoảng yêu cầu vào RAM:
    /// `Range: bytes=0-` là yêu cầu mở đầu thông thường của thẻ <video>.
    #[tokio::test]
    async fn local_media_is_streamed_in_chunks_with_content_length_for_any_range() {
        const SIZE: usize = 1024 * 1024;
        let pattern: Vec<u8> = (0..SIZE).map(|i| (i % 251) as u8).collect();
        let served = pattern.clone();
        let fake = FakeZalo::spawn(Router::new()
            .route("/big.mp4", get(move || { let served = served.clone(); async move { ([(header::CONTENT_TYPE, "video/mp4")], served) } }))).await;
        let root = Fixture::new();
        let second = Accounts::open(&root.0, None).prepare_additional("two").unwrap();
        for (dir, uid) in [(&root.0, "one"), (&second, "two")] {
            let data = json!({"uid":uid,"zpw_sek":format!("fake-{uid}"),"client":"pc","device_id":"fake-device",
                "zpw_enk":"MDEyMzQ1Njc4OWFiY2RlZg==","poll_msg_urls":[format!("http://{}/msg",fake.addr)]});
            write_private_atomic(&dir.join("session.json"), data.to_string().as_bytes()).unwrap();
        }
        let store = crate::store::Store::open(&second, "two").unwrap();
        assert!(store.record("user", "peer", &json!({"id":"big","global_msg_id":"global-big","kind":"file","file_name":"big.mp4",
            "file_url":format!("http://{}/big.mp4", fake.addr),"file_size":SIZE})).unwrap());
        drop(store);
        let app = router_with_endpoints(root.config(&[("ZALO_PC_WS","0")]).unwrap(), ZaloEndpoints::loopback(fake.addr));
        let cookie = login_ok(&app).await;
        let (code, _, saved) = send(&app, "POST", "/api/file/redownload?account=two", &cookie, r#"{"thread_id":"peer","msg_id":"big"}"#).await;
        assert_eq!((code, saved["size_bytes"].as_u64()), (200, Some(SIZE as u64)));

        async fn fetch(app: &Router, uri: &str, cookie: &str, range: Option<&str>) -> (StatusCode, HeaderMap, Vec<usize>, Vec<u8>) {
            use futures_util::StreamExt;
            let mut builder = HttpRequest::builder().uri(uri).header(header::COOKIE, cookie);
            if let Some(range) = range { builder = builder.header(header::RANGE, range); }
            let (parts, body) = app.clone().oneshot(builder.body(Body::empty()).unwrap()).await.unwrap().into_parts();
            let mut stream = body.into_data_stream();
            let (mut sizes, mut data) = (Vec::new(), Vec::new());
            tokio::time::timeout(Duration::from_secs(15), async {
                while let Some(frame) = stream.next().await { let frame = frame.unwrap(); sizes.push(frame.len()); data.extend_from_slice(&frame); }
            }).await.expect("đọc hết thân phản hồi trong 15 giây");
            (parts.status, parts.headers, sizes, data)
        }
        for route in ["download", "view"] {
            let uri = format!("/api/file/{route}?thread_id=peer&msg_id=big&account=two");
            let (code, headers, sizes, data) = fetch(&app, &uri, &cookie, Some("bytes=0-")).await;
            assert_eq!(code, 206, "{route}");
            assert_eq!(headers[header::CONTENT_RANGE], format!("bytes 0-{}/{SIZE}", SIZE - 1), "{route}");
            assert_eq!(headers[header::CONTENT_LENGTH], SIZE.to_string(), "{route}");
            assert!(sizes.len() > 1, "{route}: thân phải được phát theo nhiều khung, không phải một khối {SIZE} byte");
            assert!(data == pattern, "{route}: nội dung phải đúng từng byte");
            let (code, headers, _, data) = fetch(&app, &uri, &cookie, Some("bytes=100-199")).await;
            assert_eq!((code, headers[header::CONTENT_LENGTH].to_str().unwrap().to_owned()), (StatusCode::PARTIAL_CONTENT, "100".into()), "{route}");
            assert_eq!(headers[header::CONTENT_RANGE], format!("bytes 100-199/{SIZE}"));
            assert_eq!(data, &pattern[100..200]);
            let (code, headers, _, data) = fetch(&app, &uri, &cookie, Some("bytes=-4")).await;
            assert_eq!(code, 206, "{route}");
            assert_eq!(headers[header::CONTENT_LENGTH], "4");
            assert_eq!(data, &pattern[SIZE - 4..]);
            let (code, headers, _, data) = fetch(&app, &uri, &cookie, Some("bytes=99999999-")).await;
            assert_eq!(code, 416, "{route}");
            assert_eq!(headers[header::CONTENT_RANGE], format!("bytes */{SIZE}"));
            assert!(data.is_empty());
        }
        // Không có Range (tải về): 200, Content-Length đủ, vẫn theo luồng.
        let (code, headers, sizes, data) = fetch(&app, "/api/file/download?thread_id=peer&msg_id=big&account=two", &cookie, None).await;
        assert_eq!(code, 200);
        assert_eq!(headers[header::CONTENT_LENGTH], SIZE.to_string());
        assert!(headers.get(header::CONTENT_RANGE).is_none());
        assert!(sizes.len() > 1);
        assert!(data == pattern);
    }

    async fn bytes_with_headers(
        app: &Router,
        uri: &str,
        cookie: &str,
        range: &str,
        if_none_match: &str,
    ) -> (StatusCode, HeaderMap, Bytes) {
        let mut builder = HttpRequest::builder().uri(uri);
        if !cookie.is_empty() {
            builder = builder.header(header::COOKIE, cookie);
        }
        if !range.is_empty() {
            builder = builder.header(header::RANGE, range);
        }
        if !if_none_match.is_empty() {
            builder = builder.header(header::IF_NONE_MATCH, if_none_match);
        }
        let request = builder.body(Body::empty()).unwrap();
        let (parts, body) = app.clone().oneshot(request).await.unwrap().into_parts();
        (parts.status, parts.headers, to_bytes(body, 4 * 1024 * 1024).await.unwrap())
    }

    #[tokio::test]
    async fn photo_thumb_smaller_keeps_ratio_caches_once_dedups_concurrent_auth_and_full_original() {
        use std::os::unix::fs::MetadataExt;
        let gen_jpg = |size: &str| -> Vec<u8> {
            let output = std::process::Command::new("ffmpeg")
                .args([
                    "-hide_banner", "-loglevel", "error",
                    "-f", "lavfi", "-i", &format!("testsrc2=s={size}"),
                    "-frames:v", "1", "-q:v", "2",
                    "-f", "image2pipe", "-c:v", "mjpeg", "pipe:1",
                ])
                .output()
                .unwrap();
            assert!(output.status.success());
            assert!(output.stdout.starts_with(b"\xff\xd8\xff"));
            output.stdout
        };
        let portrait = gen_jpg("960x1280");
        let landscape = gen_jpg("1280x960");
        let remote_thumb_bytes = b"\xff\xd8\xff\xe0remote-thumb-fixture".to_vec();
        let remote_full_bytes = b"\xff\xd8\xff\xe0remote-full-fixture".to_vec();
        let rt_srv = remote_thumb_bytes.clone();
        let rf_srv = remote_full_bytes.clone();
        let fake = FakeZalo::spawn(Router::new()
            .route("/remote-thumb.jpg", get(move || {
                let b = rt_srv.clone();
                async move { ([(header::CONTENT_TYPE, "image/jpeg")], b) }
            }))
            .route("/remote-full.jpg", get(move || {
                let b = rf_srv.clone();
                async move { ([(header::CONTENT_TYPE, "image/jpeg")], b) }
            }))).await;

        let root = Fixture::new();
        let second = Accounts::open(&root.0, None).prepare_additional("two").unwrap();
        for (dir, uid) in [(&root.0, "one"), (&second, "two")] {
            let data = json!({"uid":uid,"zpw_sek":format!("fake-{uid}"),"client":"pc","device_id":"fake-device",
                "zpw_enk":"MDEyMzQ1Njc4OWFiY2RlZg=="});
            write_private_atomic(&dir.join("session.json"), data.to_string().as_bytes()).unwrap();
        }
        let base = format!("http://{}", fake.addr);
        let thread = "g-thumb-test";
        let store = crate::store::Store::open(&second, "two").unwrap();
        for (id, name, file_url, thumb_url) in [
            ("p-portrait", "portrait.jpg", format!("{base}/remote-full.jpg"), String::new()),
            ("p-landscape", "landscape.jpg", format!("{base}/remote-full.jpg"), String::new()),
            ("p-remote-with-thumb", "rw.jpg", format!("{base}/remote-full.jpg"), format!("{base}/remote-thumb.jpg")),
            ("p-remote-no-thumb", "rn.jpg", format!("{base}/remote-full.jpg"), String::new()),
        ] {
            let mut rec = json!({
                "id": id,
                "kind": "photo",
                "file_name": name,
                "file_url": file_url,
            });
            if !thumb_url.is_empty() {
                rec["thumb_url"] = json!(thumb_url);
            }
            assert!(store.record("group", thread, &rec).unwrap());
        }
        drop(store);

        let cache_dir = second.join(format!("m7-downloads-{}", crate::auth::digest("two")));
        std::fs::create_dir_all(&cache_dir).unwrap();
        for (id, data) in [("p-portrait", &portrait), ("p-landscape", &landscape)] {
            let key = crate::auth::digest(&json!(["group", thread, id, format!("{base}/remote-full.jpg")]).to_string());
            write_private_atomic(&cache_dir.join(&key), data).unwrap();
        }

        let app = router_with_endpoints(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(fake.addr));
        let cookie = login_ok(&app).await;

        let portrait_thumb_uri = format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=p-portrait&thumb=1&account=two");
        let portrait_full_uri = format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=p-portrait&account=two");

        // 1. Lần 1 sinh thumb: nhỏ hơn bản gốc, đúng tỉ lệ 360x480, Cache-Control immutable + ETag.
        let (code, headers, thumb1) = bytes_with_headers(&app, &portrait_thumb_uri, &cookie, "", "").await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "image/jpeg");
        assert_eq!(headers[header::CACHE_CONTROL], IMAGE_CACHE_CONTROL);
        assert_eq!(headers[header::VARY], "Cookie");
        let etag1 = headers[header::ETAG].to_str().unwrap().to_owned();
        assert!(etag1.starts_with("\"t-"));
        assert!(thumb1.len() < portrait.len(), "thumb phải nhỏ hơn bản gốc");
        assert_eq!(image_size::image_size(&thumb1), (360, 480));

        let thumb_files_after_1: Vec<_> = std::fs::read_dir(&cache_dir).unwrap()
            .map(Result::unwrap)
            .filter(|e| e.file_name().to_string_lossy().contains(".thumb-"))
            .collect();
        assert_eq!(thumb_files_after_1.len(), 1);
        let meta1 = std::fs::symlink_metadata(thumb_files_after_1[0].path()).unwrap();

        // 2. Lần 2 lấy từ đệm (cùng inode/mtime, cùng byte, cùng ETag).
        let (code2, headers2, thumb2) = bytes_with_headers(&app, &portrait_thumb_uri, &cookie, "", "").await;
        assert_eq!(code2, StatusCode::OK);
        assert_eq!(headers2[header::VARY], "Cookie");
        assert_eq!(headers2[header::ETAG].to_str().unwrap(), etag1);
        assert_eq!(thumb2.as_ref(), thumb1.as_ref());
        let meta2 = std::fs::symlink_metadata(thumb_files_after_1[0].path()).unwrap();
        assert_eq!((meta1.ino(), meta1.mtime(), meta1.mtime_nsec()), (meta2.ino(), meta2.mtime(), meta2.mtime_nsec()));

        // 3. If-None-Match khớp + có cookie => 304 Not Modified, thân rỗng.
        let (code304, headers304, body304) = bytes_with_headers(&app, &portrait_thumb_uri, &cookie, "", &etag1).await;
        assert_eq!(code304, StatusCode::NOT_MODIFIED);
        assert_eq!(headers304[header::CACHE_CONTROL], IMAGE_CACHE_CONTROL);
        assert_eq!(headers304[header::VARY], "Cookie");
        assert_eq!(headers304[header::ETAG].to_str().unwrap(), etag1);
        assert!(body304.is_empty());

        // 4. Chưa đăng nhập => 401 kể cả khi đã có đệm và gửi đúng If-None-Match.
        let (code401, _, _) = bytes_with_headers(&app, &portrait_thumb_uri, "", "", &etag1).await;
        assert_eq!(code401, StatusCode::UNAUTHORIZED);

        // 5. Xem ảnh lớn vẫn trả đúng bản gốc và ETag khác bản thumb.
        let (code_full, headers_full, full_data) = bytes_with_headers(&app, &portrait_full_uri, &cookie, "", "").await;
        assert_eq!(code_full, StatusCode::OK);
        assert_eq!(headers_full[header::CACHE_CONTROL], IMAGE_CACHE_CONTROL);
        assert_eq!(headers_full[header::VARY], "Cookie");
        let full_etag = headers_full[header::ETAG].to_str().unwrap().to_owned();
        assert!(full_etag.starts_with("\"f-"));
        assert_ne!(full_etag, etag1);
        assert_eq!(full_data.as_ref(), portrait.as_slice());

        // 6. 8 yêu cầu đồng thời vào ảnh ngang mới: cùng trả 200 (480x360), chỉ 1 tệp đệm.
        let land_uri = format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=p-landscape&thumb=1&account=two");
        let futs = (0..8).map(|_| bytes_with_headers(&app, &land_uri, &cookie, "", ""));
        let results = futures_util::future::join_all(futs).await;
        let first_body = results[0].2.clone();
        let first_etag = results[0].1[header::ETAG].to_str().unwrap().to_owned();
        for (c, h, b) in results {
            assert_eq!(c, StatusCode::OK);
            assert_eq!(h[header::VARY], "Cookie");
            assert_eq!(h[header::ETAG].to_str().unwrap(), first_etag);
            assert_eq!(b.as_ref(), first_body.as_ref());
            assert_eq!(image_size::image_size(&b), (480, 360));
        }
        let thumb_count: usize = std::fs::read_dir(&cache_dir).unwrap()
            .map(Result::unwrap)
            .filter(|e| e.file_name().to_string_lossy().contains(".thumb-"))
            .count();
        assert_eq!(thumb_count, 2, "chỉ 1 tệp đệm cho mỗi ảnh");

        // 7. Ảnh chưa có cục bộ: có thumb_url => dùng URL thumb Zalo; không có => dùng file_url.
        let (c_rw, h_rw, b_rw) = bytes_with_headers(&app, &format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=p-remote-with-thumb&thumb=1&account=two"), &cookie, "", "").await;
        assert_eq!(c_rw, StatusCode::OK);
        assert_eq!(h_rw[header::VARY], "Cookie");
        assert_eq!(b_rw.as_ref(), remote_thumb_bytes.as_slice());
        let (c_rn, h_rn, b_rn) = bytes_with_headers(&app, &format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=p-remote-no-thumb&thumb=1&account=two"), &cookie, "", "").await;
        assert_eq!(c_rn, StatusCode::OK);
        assert_eq!(h_rn[header::VARY], "Cookie");
        assert_eq!(b_rn.as_ref(), remote_full_bytes.as_slice());
    }

    #[tokio::test]
    async fn local_photo_view_skips_drive_hydrate_lock_and_video_keeps_existing_behavior() {
        let video_bytes = b"0123456789abcdef".to_vec();
        let vid_thumb_bytes = b"\xff\xd8\xff\xe0vidthumb".to_vec();
        let v_srv = video_bytes.clone();
        let vt_srv = vid_thumb_bytes.clone();
        let fake = FakeZalo::spawn(Router::new()
            .route("/vid.mp4", get(move || {
                let b = v_srv.clone();
                async move { ([(header::CONTENT_TYPE, "video/mp4")], b) }
            }))
            .route("/vid-thumb.jpg", get(move || {
                let b = vt_srv.clone();
                async move { ([(header::CONTENT_TYPE, "image/jpeg")], b) }
            }))).await;

        let root = Fixture::new();
        let second = Accounts::open(&root.0, None).prepare_additional("two").unwrap();
        for (dir, uid) in [(&root.0, "one"), (&second, "two")] {
            let data = json!({"uid":uid,"zpw_sek":format!("fake-{uid}"),"client":"pc","device_id":"fake-device",
                "zpw_enk":"MDEyMzQ1Njc4OWFiY2RlZg=="});
            write_private_atomic(&dir.join("session.json"), data.to_string().as_bytes()).unwrap();
        }
        let base = format!("http://{}", fake.addr);
        let thread = "g-skip-drive";
        let store = crate::store::Store::open(&second, "two").unwrap();
        assert!(store.record("group", thread, &json!({
            "id": "p-local-fast",
            "kind": "photo",
            "file_name": "small.png",
            "file_url": format!("{base}/missing.png")
        })).unwrap());
        assert!(store.record("group", thread, &json!({
            "id": "v-keep",
            "kind": "video",
            "file_name": "clip.mp4",
            "file_url": format!("{base}/vid.mp4"),
            "thumb_url": format!("{base}/vid-thumb.jpg"),
            "raw": { "content": { "href": format!("{base}/vid.mp4"), "thumb": format!("{base}/vid-thumb.jpg") } }
        })).unwrap());
        drop(store);

        let cache_dir = second.join(format!("m7-downloads-{}", crate::auth::digest("two")));
        std::fs::create_dir_all(&cache_dir).unwrap();
        let photo_key = crate::auth::digest(&json!(["group", thread, "p-local-fast", format!("{base}/missing.png")]).to_string());
        write_private_atomic(&cache_dir.join(&photo_key), PNG).unwrap();
        let video_key = crate::auth::digest(&json!(["group", thread, "v-keep", format!("{base}/vid.mp4")]).to_string());
        write_private_atomic(&cache_dir.join(&video_key), &video_bytes).unwrap();

        let app = router_with_endpoints(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(fake.addr));
        let cookie = login_ok(&app).await;

        // Giữ khoá Drive toàn cục: ảnh và video đã có cục bộ vẫn trả ngay, không bị chặn bởi hydrate_drive.
        let _drive_guard = crate::drive_backup::LOCK.lock().await;
        let (code_p, headers_p, body_p) = tokio::time::timeout(
            Duration::from_secs(2),
            bytes_with_headers(&app, &format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=p-local-fast&account=two"), &cookie, "", ""),
        ).await.expect("ảnh cục bộ không được chờ Drive LOCK");
        assert_eq!(code_p, StatusCode::OK);
        assert_eq!(headers_p[header::CACHE_CONTROL], IMAGE_CACHE_CONTROL);
        assert_eq!(body_p.as_ref(), PNG);

        let (code_vt, headers_vt, body_vt) = tokio::time::timeout(
            Duration::from_secs(2),
            bytes_with_headers(&app, &format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=v-keep&thumb=1&account=two"), &cookie, "", ""),
        ).await.expect("video thumb không được chờ Drive LOCK");
        assert_eq!(code_vt, StatusCode::OK);
        assert_eq!(headers_vt[header::CONTENT_TYPE], "image/jpeg");
        assert_eq!(body_vt.as_ref(), vid_thumb_bytes.as_slice());

        let (code_v, headers_v, body_v) = tokio::time::timeout(
            Duration::from_secs(2),
            bytes_with_headers(&app, &format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=v-keep&account=two"), &cookie, "bytes=0-3", ""),
        ).await.expect("video cục bộ không được chờ Drive LOCK");
        assert_eq!(code_v, StatusCode::PARTIAL_CONTENT);
        assert_eq!(headers_v[header::CACHE_CONTROL], MEDIA_CACHE_CONTROL);
        assert_eq!(headers_v[header::VARY], "Cookie");
        assert_eq!(body_v.as_ref(), &video_bytes[..4]);
    }

    #[tokio::test]
    async fn image_responses_vary_on_cookie_and_reject_after_logout() {
        let output = std::process::Command::new("ffmpeg")
            .args([
                "-hide_banner", "-loglevel", "error",
                "-f", "lavfi", "-i", "testsrc2=s=960x1280",
                "-frames:v", "1", "-q:v", "2",
                "-f", "image2pipe", "-c:v", "mjpeg", "pipe:1",
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        let portrait = output.stdout;
        let remote_thumb_bytes = b"\xff\xd8\xff\xe0remote-thumb-vary".to_vec();
        let rt_srv = remote_thumb_bytes.clone();
        let fake = FakeZalo::spawn(Router::new().route("/remote-thumb.jpg", get(move || {
            let b = rt_srv.clone();
            async move { ([(header::CONTENT_TYPE, "image/jpeg")], b) }
        }))).await;

        let root = Fixture::new();
        let second = Accounts::open(&root.0, None).prepare_additional("two").unwrap();
        for (dir, uid) in [(&root.0, "one"), (&second, "two")] {
            let data = json!({"uid":uid,"zpw_sek":format!("fake-{uid}"),"client":"pc","device_id":"fake-device",
                "zpw_enk":"MDEyMzQ1Njc4OWFiY2RlZg=="});
            write_private_atomic(&dir.join("session.json"), data.to_string().as_bytes()).unwrap();
        }
        let base = format!("http://{}", fake.addr);
        let thread = "g-vary-logout";
        let store = crate::store::Store::open(&second, "two").unwrap();
        assert!(store.record("group", thread, &json!({
            "id": "p-local",
            "kind": "photo",
            "file_name": "local.jpg",
            "file_url": format!("{base}/missing.jpg")
        })).unwrap());
        assert!(store.record("group", thread, &json!({
            "id": "p-remote",
            "kind": "photo",
            "file_name": "remote.jpg",
            "file_url": format!("{base}/missing-full.jpg"),
            "thumb_url": format!("{base}/remote-thumb.jpg")
        })).unwrap());
        drop(store);

        let cache_dir = second.join(format!("m7-downloads-{}", crate::auth::digest("two")));
        std::fs::create_dir_all(&cache_dir).unwrap();
        let key = crate::auth::digest(&json!(["group", thread, "p-local", format!("{base}/missing.jpg")]).to_string());
        write_private_atomic(&cache_dir.join(&key), &portrait).unwrap();

        let app = router_with_endpoints(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(fake.addr));
        let cookie = login_ok(&app).await;

        let local_thumb_uri = format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=p-local&thumb=1&account=two");
        let local_full_uri = format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=p-local&account=two");
        let remote_thumb_uri = format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=p-remote&thumb=1&account=two");

        let (code, headers, _) = bytes_with_headers(&app, &local_thumb_uri, &cookie, "", "").await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(headers[header::VARY], "Cookie");
        let local_thumb_etag = headers[header::ETAG].to_str().unwrap().to_owned();

        let (code, headers, _) = bytes_with_headers(&app, &local_thumb_uri, &cookie, "", &local_thumb_etag).await;
        assert_eq!(code, StatusCode::NOT_MODIFIED);
        assert_eq!(headers[header::VARY], "Cookie");

        let (code, headers, _) = bytes_with_headers(&app, &local_full_uri, &cookie, "", "").await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(headers[header::VARY], "Cookie");
        let local_full_etag = headers[header::ETAG].to_str().unwrap().to_owned();

        let (code, headers, _) = bytes_with_headers(&app, &local_full_uri, &cookie, "", &local_full_etag).await;
        assert_eq!(code, StatusCode::NOT_MODIFIED);
        assert_eq!(headers[header::VARY], "Cookie");

        let (code, headers, body) = bytes_with_headers(&app, &remote_thumb_uri, &cookie, "", "").await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(headers[header::VARY], "Cookie");
        assert_eq!(body.as_ref(), remote_thumb_bytes.as_slice());
        let remote_thumb_etag = headers[header::ETAG].to_str().unwrap().to_owned();

        let (code, headers, _) = bytes_with_headers(&app, &remote_thumb_uri, &cookie, "", &remote_thumb_etag).await;
        assert_eq!(code, StatusCode::NOT_MODIFIED);
        assert_eq!(headers[header::VARY], "Cookie");

        let (logout_code, logout_headers, _) = send(&app, "POST", "/api/app/logout", &cookie, "{}").await;
        assert_eq!(logout_code, 200);
        assert!(logout_headers[header::SET_COOKIE].to_str().unwrap().contains("Max-Age=0"));

        for (uri, etag) in [
            (local_thumb_uri.as_str(), local_thumb_etag.as_str()),
            (local_full_uri.as_str(), local_full_etag.as_str()),
            (remote_thumb_uri.as_str(), remote_thumb_etag.as_str()),
        ] {
            for auth_cookie in ["", cookie.as_str()] {
                for inm in ["", etag] {
                    let (code, _, _) = bytes_with_headers(&app, uri, auth_cookie, "", inm).await;
                    assert_eq!(code, StatusCode::UNAUTHORIZED);
                }
            }
        }
    }

    #[tokio::test]
    async fn cached_image_is_not_reused_after_logout_with_private_http_cache() {
        struct CachedEntry {
            status: StatusCode,
            headers: HeaderMap,
            body: Vec<u8>,
            fresh_until: std::time::Instant,
            vary_headers: Vec<(String, Option<String>)>,
        }

        struct PrivateBrowserCache {
            client: reqwest::Client,
            base_url: String,
            cookies: HashMap<String, String>,
            entries: HashMap<String, Vec<CachedEntry>>,
            network_hits: usize,
        }

        impl PrivateBrowserCache {
            fn new(base_url: String) -> Self {
                let client = reqwest::Client::builder()
                    .no_proxy()
                    .cookie_store(false)
                    .build()
                    .unwrap();
                Self {
                    client,
                    base_url,
                    cookies: HashMap::new(),
                    entries: HashMap::new(),
                    network_hits: 0,
                }
            }

            fn cookie_header(&self) -> String {
                let mut pairs: Vec<(&str, &str)> = self
                    .cookies
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str()))
                    .collect();
                pairs.sort_unstable_by_key(|(k, _)| *k);
                pairs
                    .into_iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<String>>()
                    .join("; ")
            }

            fn apply_set_cookies(&mut self, headers: &HeaderMap) {
                for raw in headers.get_all(header::SET_COOKIE) {
                    let Ok(text) = raw.to_str() else {
                        continue;
                    };
                    let mut parts = text.split(';');
                    let Some(pair) = parts.next() else {
                        continue;
                    };
                    let Some((name, value)) = pair.split_once('=') else {
                        continue;
                    };
                    let name = name.trim();
                    let value = value.trim();
                    let max_age_zero = parts.any(|attr| {
                        let attr = attr.trim().to_ascii_lowercase();
                        attr.strip_prefix("max-age=")
                            .is_some_and(|v| v.trim() == "0")
                    });
                    if max_age_zero || value.is_empty() {
                        self.cookies.remove(name);
                    } else {
                        self.cookies.insert(name.to_owned(), value.to_owned());
                    }
                }
            }

            fn parse_max_age(headers: &HeaderMap) -> Option<u64> {
                let mut max_age: Option<u64> = None;
                for raw in headers.get_all(header::CACHE_CONTROL) {
                    let Ok(text) = raw.to_str() else {
                        continue;
                    };
                    for dir in text.split(',') {
                        let dir = dir.trim();
                        if let Some((key, val)) = dir.split_once('=') {
                            let key_l = key.trim().to_ascii_lowercase();
                            if key_l == "no-store" || key_l == "no-cache" {
                                return None;
                            }
                            if key_l == "max-age" {
                                max_age = val
                                    .trim()
                                    .trim_matches('\x22')
                                    .parse::<u64>()
                                    .ok()
                                    .filter(|n| *n > 0);
                            }
                        } else {
                            let key_l = dir.to_ascii_lowercase();
                            if key_l == "no-store" || key_l == "no-cache" {
                                return None;
                            }
                        }
                    }
                }
                max_age
            }

            fn request_header_value(&self, name_lower: &str) -> Option<String> {
                if name_lower == "cookie" {
                    let hdr = self.cookie_header();
                    if hdr.is_empty() { None } else { Some(hdr) }
                } else {
                    None
                }
            }

            async fn login(&mut self, body: &str) {
                let resp = self
                    .client
                    .post(format!("{}/api/app/login", self.base_url))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(body.to_owned())
                    .send()
                    .await
                    .unwrap();
                let status: StatusCode = resp.status();
                let headers: HeaderMap = resp.headers().clone();
                self.apply_set_cookies(&headers);
                assert_eq!(status, StatusCode::OK);
            }

            async fn logout(&mut self) {
                let cookie = self.cookie_header();
                let mut req = self
                    .client
                    .post(format!("{}/api/app/logout", self.base_url))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body("{}");
                if !cookie.is_empty() {
                    req = req.header(header::COOKIE, cookie);
                }
                let resp = req.send().await.unwrap();
                let status: StatusCode = resp.status();
                let headers: HeaderMap = resp.headers().clone();
                self.apply_set_cookies(&headers);
                assert_eq!(status, StatusCode::OK);
            }

            async fn get_cached(&mut self, path: &str) -> (bool, StatusCode, HeaderMap, Vec<u8>) {
                let now = std::time::Instant::now();
                if let Some(list) = self.entries.get(path) {
                    if let Some(hit) = list.iter().find(|entry| {
                        now < entry.fresh_until
                            && entry.vary_headers.iter().all(|(name, saved)| {
                                name != "*"
                                    && self.request_header_value(name).as_deref()
                                        == saved.as_deref()
                            })
                    }) {
                        return (true, hit.status, hit.headers.clone(), hit.body.clone());
                    }
                }

                self.network_hits += 1;
                let cookie = self.cookie_header();
                let mut req = self.client.get(format!("{}{}", self.base_url, path));
                if !cookie.is_empty() {
                    req = req.header(header::COOKIE, cookie);
                }
                let resp = req.send().await.unwrap();
                let status: StatusCode = resp.status();
                let headers: HeaderMap = resp.headers().clone();
                self.apply_set_cookies(&headers);
                let body: Vec<u8> = resp.bytes().await.unwrap().to_vec();

                if status == StatusCode::OK {
                    if let Some(max_age) = Self::parse_max_age(&headers) {
                        let mut vary_names: Vec<String> = Vec::new();
                        let mut has_star = false;
                        for raw in headers.get_all(header::VARY) {
                            let Ok(text) = raw.to_str() else {
                                continue;
                            };
                            for part in text.split(',') {
                                let name = part.trim().to_ascii_lowercase();
                                if name.is_empty() {
                                    continue;
                                }
                                if name == "*" {
                                    has_star = true;
                                } else if !vary_names.contains(&name) {
                                    vary_names.push(name);
                                }
                            }
                        }
                        if !has_star {
                            let vary_headers: Vec<(String, Option<String>)> = vary_names
                                .into_iter()
                                .map(|name| {
                                    let val = self.request_header_value(&name);
                                    (name, val)
                                })
                                .collect();
                            let entry = CachedEntry {
                                status,
                                headers: headers.clone(),
                                body: body.clone(),
                                fresh_until: std::time::Instant::now() + Duration::from_secs(max_age),
                                vary_headers,
                            };
                            self.entries.entry(path.to_owned()).or_default().push(entry);
                        }
                    }
                }

                (false, status, headers, body)
            }
        }

        let output = std::process::Command::new("ffmpeg")
            .args([
                "-hide_banner", "-loglevel", "error",
                "-f", "lavfi", "-i", "testsrc2=s=960x1280",
                "-frames:v", "1", "-q:v", "2",
                "-f", "image2pipe", "-c:v", "mjpeg", "pipe:1",
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        let portrait = output.stdout;
        let remote_thumb_bytes = b"\xff\xd8\xff\xe0remote-thumb-vary".to_vec();
        let rt_srv = remote_thumb_bytes.clone();
        let fake = FakeZalo::spawn(Router::new().route("/remote-thumb.jpg", get(move || {
            let b = rt_srv.clone();
            async move { ([(header::CONTENT_TYPE, "image/jpeg")], b) }
        }))).await;

        let root = Fixture::new();
        let second = Accounts::open(&root.0, None).prepare_additional("two").unwrap();
        for (dir, uid) in [(&root.0, "one"), (&second, "two")] {
            let data = json!({"uid":uid,"zpw_sek":format!("fake-{uid}"),"client":"pc","device_id":"fake-device",
                "zpw_enk":"MDEyMzQ1Njc4OWFiY2RlZg=="});
            write_private_atomic(&dir.join("session.json"), data.to_string().as_bytes()).unwrap();
        }
        let base = format!("http://{}", fake.addr);
        let thread = "g-vary-private-cache";
        let store = crate::store::Store::open(&second, "two").unwrap();
        assert!(store.record("group", thread, &json!({
            "id": "p-local",
            "kind": "photo",
            "file_name": "local.jpg",
            "file_url": format!("{base}/missing.jpg")
        })).unwrap());
        assert!(store.record("group", thread, &json!({
            "id": "p-remote",
            "kind": "photo",
            "file_name": "remote.jpg",
            "file_url": format!("{base}/missing-full.jpg"),
            "thumb_url": format!("{base}/remote-thumb.jpg")
        })).unwrap());
        drop(store);

        let cache_dir = second.join(format!("m7-downloads-{}", crate::auth::digest("two")));
        std::fs::create_dir_all(&cache_dir).unwrap();
        let key = crate::auth::digest(&json!(["group", thread, "p-local", format!("{base}/missing.jpg")]).to_string());
        write_private_atomic(&cache_dir.join(&key), &portrait).unwrap();

        let app = router_with_endpoints(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(fake.addr));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await;
        });

        let local_thumb_uri = format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=p-local&thumb=1&account=two");
        let local_full_uri = format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=p-local&account=two");
        let remote_thumb_uri = format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=p-remote&thumb=1&account=two");

        let mut browser = PrivateBrowserCache::new(format!("http://{addr}"));
        browser.login(r#"{"username":"nguoi-thu","password":"mat-khau-gia-de-thu"}"#).await;

        let mut first_bodies: Vec<(String, Vec<u8>)> = Vec::with_capacity(3);
        for (uri, label) in [
            (local_thumb_uri.as_str(), "local_thumb"),
            (local_full_uri.as_str(), "local_full"),
            (remote_thumb_uri.as_str(), "remote_thumb"),
        ] {
            let hits_before = browser.network_hits;
            let (from_cache, status, headers, body) = browser.get_cached(uri).await;
            assert!(!from_cache, "{label} lần 1 không được hit cache");
            assert_eq!(browser.network_hits, hits_before + 1, "{label} lần 1 phải gọi mạng");
            assert_eq!(status, StatusCode::OK, "{label} lần 1");
            assert_eq!(headers[header::VARY], "Cookie", "{label}");
            assert_eq!(headers[header::CACHE_CONTROL], IMAGE_CACHE_CONTROL, "{label}");
            match label {
                "local_thumb" => assert!(body.len() < portrait.len(), "{label}"),
                "local_full" => assert_eq!(body.as_slice(), portrait.as_slice(), "{label}"),
                "remote_thumb" => assert_eq!(body.as_slice(), remote_thumb_bytes.as_slice(), "{label}"),
                _ => unreachable!(),
            }

            let hits_after_first = browser.network_hits;
            let (from_cache2, status2, _headers2, body2) = browser.get_cached(uri).await;
            assert!(from_cache2, "{label} lần 2 phải hit cache riêng tư");
            assert_eq!(browser.network_hits, hits_after_first, "{label} lần 2 không được gọi mạng");
            assert_eq!(status2, StatusCode::OK, "{label} lần 2");
            assert_eq!(body2, body, "{label} lần 2");

            first_bodies.push((uri.to_owned(), body));
        }

        browser.logout().await;
        assert!(!browser.cookies.contains_key("zalo_pc_app"));

        for (uri, first_body) in &first_bodies {
            let hits_before = browser.network_hits;
            let (from_cache, status, _headers, body) = browser.get_cached(uri).await;
            assert!(!from_cache, "không được dùng lại ảnh từ cache sau đăng xuất: {uri}");
            assert_eq!(browser.network_hits, hits_before + 1, "phải gọi mạng lại sau đăng xuất: {uri}");
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri}");
            assert_ne!(body.as_slice(), first_body.as_slice(), "{uri}");
        }

        server_task.abort();
    }

    #[tokio::test]
    async fn photo_thumb_prefers_zalo_thumb_url_before_drive_hydrate_when_drive_lock_held() {
        let drive_thumb_bytes = b"\xff\xd8\xff\xe0drive-thumb-ok".to_vec();
        let drive_full_bytes = b"\xff\xd8\xff\xe0drive-full-ok".to_vec();
        let dt_srv = drive_thumb_bytes.clone();
        let df_srv = drive_full_bytes.clone();
        let fake = FakeZalo::spawn(Router::new()
            .route("/drive-thumb.jpg", get(move || {
                let b = dt_srv.clone();
                async move { ([(header::CONTENT_TYPE, "image/jpeg")], b) }
            }))
            .route("/gone-thumb.jpg", get(|| async { (StatusCode::GONE, "het han") }))
            .route("/drive-full.jpg", get(move || {
                let b = df_srv.clone();
                async move { ([(header::CONTENT_TYPE, "image/jpeg")], b) }
            }))).await;

        let root = Fixture::new();
        let second = Accounts::open(&root.0, None).prepare_additional("two").unwrap();
        for (dir, uid) in [(&root.0, "one"), (&second, "two")] {
            let data = json!({"uid":uid,"zpw_sek":format!("fake-{uid}"),"client":"pc","device_id":"fake-device",
                "zpw_enk":"MDEyMzQ1Njc4OWFiY2RlZg=="});
            write_private_atomic(&dir.join("session.json"), data.to_string().as_bytes()).unwrap();
        }
        write_private_atomic(&second.join("drive.json"), b"{}").unwrap();

        let base = format!("http://{}", fake.addr);
        let thread = "g-drive-thumb";
        let store = crate::store::Store::open(&second, "two").unwrap();
        assert!(store.record("group", thread, &json!({
            "id": "p-drive-thumb",
            "kind": "photo",
            "file_name": "drive.jpg",
            "file_url": format!("{base}/drive-full.jpg"),
            "thumb_url": format!("{base}/drive-thumb.jpg")
        })).unwrap());
        assert!(store.record("group", thread, &json!({
            "id": "p-drive-gone",
            "kind": "photo",
            "file_name": "gone.jpg",
            "file_url": format!("{base}/drive-full.jpg"),
            "thumb_url": format!("{base}/gone-thumb.jpg")
        })).unwrap());
        drop(store);

        let app = router_with_endpoints(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(fake.addr));
        let cookie = login_ok(&app).await;

        let _drive_guard = crate::drive_backup::LOCK.lock().await;
        let (code, headers, body) = tokio::time::timeout(
            Duration::from_secs(2),
            bytes_with_headers(
                &app,
                &format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=p-drive-thumb&thumb=1&account=two"),
                &cookie,
                "",
                "",
            ),
        ).await.expect("thumb Zalo không được bị chặn bởi Drive LOCK");
        assert_eq!(code, StatusCode::OK);
        assert_eq!(headers[header::VARY], "Cookie");
        assert_eq!(body.as_ref(), drive_thumb_bytes.as_slice());

        drop(_drive_guard);
        let (gone_code, _, _) = bytes_with_headers(
            &app,
            &format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=p-drive-gone&thumb=1&account=two"),
            &cookie,
            "",
            "",
        ).await;
        assert_eq!(gone_code, StatusCode::GONE);
    }

    #[tokio::test]
    async fn photo_thumb_real_png_webp_and_fallback_never_immutable() {
        fn make_textured_rgb_png(w: u32, h: u32) -> Vec<u8> {
            use std::io::Write as _;
            fn push_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
                out.extend_from_slice(&(data.len() as u32).to_be_bytes());
                out.extend_from_slice(kind);
                out.extend_from_slice(data);
                let mut crc = flate2::Crc::new();
                crc.update(kind);
                crc.update(data);
                out.extend_from_slice(&crc.sum().to_be_bytes());
            }
            let mut ihdr = Vec::with_capacity(13);
            ihdr.extend_from_slice(&w.to_be_bytes());
            ihdr.extend_from_slice(&h.to_be_bytes());
            ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
            let row_len = 1 + (w as usize) * 3;
            let mut raw = Vec::with_capacity(row_len * h as usize);
            for y in 0..h {
                raw.push(0);
                for x in 0..w {
                    let r = (x.wrapping_mul(37).wrapping_add(y.wrapping_mul(17)) & 0xff) as u8;
                    let g = (x.wrapping_mul(13).wrapping_add(y.wrapping_mul(53)) & 0xff) as u8;
                    let b = (x.wrapping_mul(29).wrapping_add(y.wrapping_mul(41)).wrapping_add((x ^ y).wrapping_mul(7)) & 0xff) as u8;
                    raw.extend_from_slice(&[r, g, b]);
                }
            }
            let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
            enc.write_all(&raw).unwrap();
            let idat = enc.finish().unwrap();
            let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
            push_chunk(&mut out, b"IHDR", &ihdr);
            push_chunk(&mut out, b"IDAT", &idat);
            push_chunk(&mut out, b"IEND", &[]);
            out
        }

        let fake = FakeZalo::spawn(Router::new()).await;
        let root = Fixture::new();
        let second = Accounts::open(&root.0, None).prepare_additional("two").unwrap();
        for (dir, uid) in [(&root.0, "one"), (&second, "two")] {
            let data = json!({"uid":uid,"zpw_sek":format!("fake-{uid}"),"client":"pc","device_id":"fake-device",
                "zpw_enk":"MDEyMzQ1Njc4OWFiY2RlZg=="});
            write_private_atomic(&dir.join("session.json"), data.to_string().as_bytes()).unwrap();
        }

        let real_png = make_textured_rgb_png(960, 1280);
        assert_eq!(image_size::image_size(&real_png), (960, 1280));
        let webp_path = root.0.join("fixture-1280x720.webp");
        let webp_out = std::process::Command::new("ffmpeg")
            .args([
                "-hide_banner", "-loglevel", "error", "-y", "-threads", "1",
                "-f", "lavfi", "-i", "testsrc2=s=1280x720",
                "-frames:v", "1", "-c:v", "libwebp", "-f", "webp",
            ])
            .arg(&webp_path)
            .output()
            .ok();
        let real_webp = match webp_out {
            Some(out) if out.status.success() => std::fs::read(&webp_path).unwrap(),
            _ => {
                use base64::{Engine as _, engine::general_purpose::STANDARD};
                STANDARD
                    .decode("UklGRk4AAABXRUJQVlA4TEEAAAAv/8SzAAdQvKIUuf8BBW3bMOUPvzuO6H+G//znP//5z3/+85///Oc///nPf/7zn//85z//+c9//vOf//znP/+rAQA=")
                    .unwrap()
            }
        };
        assert_eq!(image_size::image_size(&real_webp), (1280, 720));

        let base = format!("http://{}", fake.addr);
        let thread = "g-png-webp-fallback";
        let store = crate::store::Store::open(&second, "two").unwrap();
        for (id, name) in [
            ("p-real-png", "real.png"),
            ("p-real-webp", "real.webp"),
            ("p-bad-png", "bad.png"),
        ] {
            assert!(store.record("group", thread, &json!({
                "id": id,
                "kind": "photo",
                "file_name": name,
                "file_url": format!("{base}/{name}")
            })).unwrap());
        }
        drop(store);

        let cache_dir = second.join(format!("m7-downloads-{}", crate::auth::digest("two")));
        std::fs::create_dir_all(&cache_dir).unwrap();
        for (id, name, data) in [
            ("p-real-png", "real.png", real_png.as_slice()),
            ("p-real-webp", "real.webp", real_webp.as_slice()),
            ("p-bad-png", "bad.png", PNG),
        ] {
            let key = crate::auth::digest(&json!(["group", thread, id, format!("{base}/{name}")]).to_string());
            write_private_atomic(&cache_dir.join(&key), data).unwrap();
        }

        let app = router_with_endpoints(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(fake.addr));
        let cookie = login_ok(&app).await;

        for (id, expected_size) in [("p-real-png", (360, 480)), ("p-real-webp", (480, 270))] {
            let uri = format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id={id}&thumb=1&account=two");
            let (code, headers, body) = bytes_with_headers(&app, &uri, &cookie, "", "").await;
            assert_eq!(code, StatusCode::OK, "{id}");
            assert_eq!(headers[header::CONTENT_TYPE], "image/jpeg", "{id}");
            assert_eq!(headers[header::VARY], "Cookie", "{id}");
            assert_eq!(headers[header::CACHE_CONTROL], IMAGE_CACHE_CONTROL, "{id}");
            assert!(headers[header::ETAG].to_str().unwrap().starts_with("\"t-"), "{id}");
            assert_eq!(image_size::image_size(&body), expected_size, "{id}");
        }

        let bad_uri = format!("/api/file/view?thread_type=group&thread_id={thread}&msg_id=p-bad-png&thumb=1&account=two");
        let (code, headers, body) = bytes_with_headers(&app, &bad_uri, &cookie, "", "").await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "image/png");
        assert_eq!(headers[header::VARY], "Cookie");
        let cc = headers[header::CACHE_CONTROL].to_str().unwrap();
        assert_eq!(cc, THUMB_FALLBACK_CACHE_CONTROL);
        assert!(!cc.contains("immutable"));
        assert!(!cc.contains("31536000"));
        let bad_etag = headers[header::ETAG].to_str().unwrap().to_owned();
        assert!(bad_etag.starts_with("\"f-"));
        assert_eq!(body.as_ref(), PNG);

        let (code304, headers304, _) = bytes_with_headers(&app, &bad_uri, &cookie, "", &bad_etag).await;
        assert_eq!(code304, StatusCode::NOT_MODIFIED);
        assert_eq!(headers304[header::CACHE_CONTROL], THUMB_FALLBACK_CACHE_CONTROL);
        assert_eq!(headers304[header::VARY], "Cookie");
    }

    async fn http_fetch_timed(
        client: &reqwest::Client,
        url: &str,
        cookie: &str,
        if_none_match: Option<&str>,
    ) -> (StatusCode, HeaderMap, Vec<u8>, u128, u128) {
        let mut req = client.get(url);
        if !cookie.is_empty() {
            req = req.header(header::COOKIE, cookie);
        }
        if let Some(etag) = if_none_match {
            req = req.header(header::IF_NONE_MATCH, etag);
        }
        let t0 = std::time::Instant::now();
        let mut resp = req.send().await.unwrap();
        let status: StatusCode = resp.status();
        let headers: HeaderMap = resp.headers().clone();
        let mut data: Vec<u8> = Vec::new();
        let mut ttfb_us: Option<u128> = None;
        while let Some(chunk) = resp.chunk().await.unwrap() {
            if ttfb_us.is_none() && !chunk.is_empty() {
                ttfb_us = Some(t0.elapsed().as_micros());
            }
            data.extend_from_slice(&chunk);
        }
        let total_us: u128 = t0.elapsed().as_micros();
        let ttfb_us: u128 = ttfb_us.unwrap_or(total_us);
        (status, headers, data, ttfb_us, total_us)
    }

    #[tokio::test]
    async fn http_fetch_timed_records_ttfb_at_first_body_byte_not_headers() {
        let app = Router::new().route(
            "/delayed",
            get(|| async {
                let stream = futures_util::stream::unfold(0u8, |state| async move {
                    match state {
                        0u8 => {
                            tokio::time::sleep(Duration::from_millis(45)).await;
                            Some((
                                Ok::<Bytes, std::convert::Infallible>(Bytes::from_static(b"first")),
                                1u8,
                            ))
                        }
                        1u8 => {
                            tokio::time::sleep(Duration::from_millis(45)).await;
                            Some((
                                Ok::<Bytes, std::convert::Infallible>(Bytes::from_static(b"second")),
                                2u8,
                            ))
                        }
                        _ => None,
                    }
                });
                Body::from_stream(stream)
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let (status, _headers, body, ttfb_us, total_us) =
            http_fetch_timed(&client, &format!("http://{addr}/delayed"), "", None).await;
        server.abort();
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body.as_slice(), b"firstsecond");
        assert!(ttfb_us >= 35_000, "ttfb_us={ttfb_us} phải đợi byte đầu của body");
        assert!(total_us >= ttfb_us + 30_000, "total_us={total_us} ttfb_us={ttfb_us}");
    }

    #[tokio::test]
    #[ignore]
    async fn bench_48_photos_cold_warm_ttfb_bytes_and_step_timings() {
        fn percentile_ms(samples_us: &[u128], pct: f64) -> f64 {
            if samples_us.is_empty() {
                return 0.0;
            }
            let mut sorted = samples_us.to_vec();
            sorted.sort_unstable();
            let idx = ((sorted.len() - 1) as f64 * pct).round() as usize;
            sorted[idx.min(sorted.len() - 1)] as f64 / 1000.0
        }
        fn avg_ms(samples_us: &[u128]) -> f64 {
            if samples_us.is_empty() {
                return 0.0;
            }
            let sum: u128 = samples_us.iter().copied().sum();
            sum as f64 / samples_us.len() as f64 / 1000.0
        }
        #[allow(clippy::too_many_arguments)]
        async fn run_pass(
            label: &str,
            client: &reqwest::Client,
            base_url: &str,
            cookie: &str,
            thread: &str,
            thumb: bool,
            concurrency: usize,
            etags: Option<&HashMap<String, String>>,
            expected_status: StatusCode,
        ) -> (u64, HashMap<String, String>) {
            let sem = Arc::new(tokio::sync::Semaphore::new(concurrency));
            let mut set = tokio::task::JoinSet::new();
            let wall_start = std::time::Instant::now();
            for i in 0..48usize {
                let id = format!("p-{i:02}");
                let url = if thumb {
                    format!("{base_url}/api/file/view?thread_type=group&thread_id={thread}&msg_id={id}&thumb=1&account=two")
                } else {
                    format!("{base_url}/api/file/view?thread_type=group&thread_id={thread}&msg_id={id}&account=two")
                };
                let inm = etags.and_then(|m| m.get(&id).cloned());
                let client_c = client.clone();
                let cookie_c = cookie.to_owned();
                let sem_c = sem.clone();
                set.spawn(async move {
                    let _permit = sem_c.acquire_owned().await.unwrap();
                    let (status, headers, data, ttfb_us, total_us) =
                        http_fetch_timed(&client_c, &url, &cookie_c, inm.as_deref()).await;
                    let etag = headers
                        .get(header::ETAG)
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_owned);
                    (id, status, data.len(), ttfb_us, total_us, etag)
                });
            }
            let mut ttfbs = Vec::with_capacity(48);
            let mut totals = Vec::with_capacity(48);
            let mut total_bytes: u64 = 0;
            let mut out_etags = HashMap::with_capacity(48);
            while let Some(joined) = set.join_next().await {
                let (id, status, len, ttfb_us, total_us, etag) = joined.unwrap();
                assert_eq!(status, expected_status, "{label} {id}");
                ttfbs.push(ttfb_us);
                totals.push(total_us);
                total_bytes += len as u64;
                if let Some(tag) = etag {
                    out_etags.insert(id, tag);
                }
            }
            let wall_ms = wall_start.elapsed().as_secs_f64() * 1000.0;
            eprintln!(
                "[bench_48_photos] pass={label} concurrency={concurrency} wall_ms={wall_ms:.2} total_bytes={total_bytes} ttfb_avg_ms={:.2} ttfb_p50_ms={:.2} ttfb_p95_ms={:.2} total_avg_ms={:.2} total_p50_ms={:.2} total_p95_ms={:.2}",
                avg_ms(&ttfbs),
                percentile_ms(&ttfbs, 0.50),
                percentile_ms(&ttfbs, 0.95),
                avg_ms(&totals),
                percentile_ms(&totals, 0.50),
                percentile_ms(&totals, 0.95),
            );
            (total_bytes, out_etags)
        }

        let output = std::process::Command::new("ffmpeg")
            .args([
                "-hide_banner", "-loglevel", "error",
                "-f", "lavfi", "-i", "testsrc2=s=960x1280",
                "-frames:v", "1", "-q:v", "2",
                "-f", "image2pipe", "-c:v", "mjpeg", "pipe:1",
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        let base_jpg = output.stdout;
        assert!(base_jpg.starts_with(b"\xff\xd8\xff"));

        let fake = FakeZalo::spawn(Router::new()).await;
        let root = Fixture::new();
        let second = Accounts::open(&root.0, None).prepare_additional("two").unwrap();
        for (dir, uid) in [(&root.0, "one"), (&second, "two")] {
            let data = json!({"uid":uid,"zpw_sek":format!("fake-{uid}"),"client":"pc","device_id":"fake-device",
                "zpw_enk":"MDEyMzQ1Njc4OWFiY2RlZg=="});
            write_private_atomic(&dir.join("session.json"), data.to_string().as_bytes()).unwrap();
        }
        write_private_atomic(&second.join("drive.json"), b"{}").unwrap();

        let base = format!("http://{}", fake.addr);
        let thread = "g-bench-48";
        let store = crate::store::Store::open(&second, "two").unwrap();
        let cache_dir = second.join(format!("m7-downloads-{}", crate::auth::digest("two")));
        std::fs::create_dir_all(&cache_dir).unwrap();
        for i in 0..48usize {
            let id = format!("p-{i:02}");
            let name = format!("photo-{i:02}.jpg");
            let file_url = format!("{base}/{name}");
            assert!(store.record("group", thread, &json!({
                "id": id,
                "kind": "photo",
                "file_name": name,
                "file_url": file_url
            })).unwrap());
            let mut data = base_jpg.clone();
            data.extend_from_slice(format!("\nralo-bench-photo-{i:02}\n").as_bytes());
            let key = crate::auth::digest(&json!(["group", thread, id, file_url]).to_string());
            write_private_atomic(&cache_dir.join(&key), &data).unwrap();
        }
        drop(store);

        let app = router_with_endpoints(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(fake.addr));
        let cookie = login_ok(&app).await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await;
        });
        let client = reqwest::Client::builder()
            .no_proxy()
            .pool_max_idle_per_host(24)
            .build()
            .unwrap();
        let base_url = format!("http://{addr}");

        let (cold_bytes, _) = run_pass("cold_thumb", &client, &base_url, &cookie, thread, true, 20, None, StatusCode::OK).await;
        let (warm_bytes, warm_etags) = run_pass("warm_thumb", &client, &base_url, &cookie, thread, true, 20, None, StatusCode::OK).await;
        let (_seq_bytes, _) = run_pass("seq_warm_thumb", &client, &base_url, &cookie, thread, true, 1, None, StatusCode::OK).await;
        let (not_mod_bytes, _) = run_pass("conditional_304", &client, &base_url, &cookie, thread, true, 20, Some(&warm_etags), StatusCode::NOT_MODIFIED).await;
        let (full_bytes, _) = run_pass("new_full_photo", &client, &base_url, &cookie, thread, false, 20, None, StatusCode::OK).await;

        assert!(cold_bytes < full_bytes);
        assert_eq!(warm_bytes, cold_bytes);
        assert_eq!(not_mod_bytes, 0);
        server_task.abort();
    }
}
