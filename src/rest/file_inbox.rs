use std::{collections::HashMap, sync::Arc, time::Duration};

use axum::{Json, body::Bytes, extract::{Request, State}, http::{StatusCode, header::{self, HeaderMap, HeaderValue}}, response::{IntoResponse, Response}};
use serde_json::json;

use crate::zalo::{cursor::text, file_inbox::{Attachment, Error}, image_size};
use super::{App, error, m7_account, send};

const LOCAL_TIMEOUT: Duration = Duration::from_secs(30);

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

pub(super) async fn view(State(app): State<Arc<App>>, request: Request) -> Response {
    let (ingress, inbox) = match super::receive::local_store_and_inbox(&app, request.headers()) { Ok(value) => value, Err(error) => return error };
    let query = query(&request);
    let id = get(&query,"msg_id");
    let Some(thread) = Thread::parse(get(&query,"thread_type"), get(&query,"thread_id")).filter(|_| !id.is_empty()) else { return missing_keys(); };
    let (_, aliases) = resolve_thread_aliases(&app, &thread.kind, &thread.id);
    let file = match lookup_many(&ingress.store, &thread.kind, aliases, id).await { Ok(file) => file, Err(error) => return error };
    let Some(file) = file else { return error(StatusCode::NOT_FOUND, "tin khong co anh/video de xem"); };
    let want_thumb = get(&query,"thumb") == "1";
    let use_local = !(want_thumb && file.message["kind"].as_str() == Some("video") && file.has_thumb());
    if use_local {
        // Đọc ĐÚNG khoảng Range từ đĩa (không nạp cả tệp ≤150 MiB vào RAM cho mỗi yêu cầu tua video).
        if let Some(local) = local_window(&inbox, file.clone(), request.headers().get(header::RANGE).cloned()).await {
            let mime = mime_for_name(&file.name).unwrap_or(match file.message["kind"].as_str() { Some("photo") => "image/jpeg", Some("video") => "video/mp4", _ => "" });
            let mime = canonical_media_mime(mime, &local.head);
            if !["image/","audio/","video/"].iter().any(|prefix| mime.starts_with(prefix)) || mime == "image/svg+xml" {
                return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "khong phai anh/video/am thanh");
            }
            let size = local.size;
            let mut headers = bytes_headers(mime, "inline");
            headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=3600"));
            let body = local_body(local.file, local.len);
            return match local.window {
                Ok(Some((first,last))) => {
                    headers.insert(header::CONTENT_RANGE, format!("bytes {first}-{last}/{size}").parse().unwrap());
                    (StatusCode::PARTIAL_CONTENT, with_length(headers, local.len), body).into_response()
                }
                Ok(None) => (with_length(headers, local.len), body).into_response(),
                Err(()) => (StatusCode::RANGE_NOT_SATISFIABLE, [(header::CONTENT_RANGE,format!("bytes */{size}"))]).into_response(),
            };
        }
    }
    let source = file.view_url(want_thumb);
    if source.is_empty() { return error(StatusCode::NOT_FOUND, "tin khong co anh/video de xem"); }
    #[cfg(test)]
    let (view_timeout, view_policy) = TEST_VIEW_OVERRIDE
        .try_with(|v| *v)
        .unwrap_or((LOCAL_TIMEOUT, crate::calls::source::ZaloFileHttpPolicy::default()));
    #[cfg(not(test))]
    let (view_timeout, view_policy) = (LOCAL_TIMEOUT, crate::calls::source::ZaloFileHttpPolicy::default());
    let fetched = match inbox.fetch_with_policy(source, request.headers().get(header::RANGE).cloned(), view_timeout, view_policy).await {
        Ok(value) => value,
        Err(err) => {
            eprintln!("[file_view] thread={}:{} msg_id={} loi={}", file.kind, file.thread, id, err.message());
            return view_upstream_error(err);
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
    let mut headers = bytes_headers(mime, "inline");
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=3600"));
    if let Some(value) = fetched.headers.get(header::CONTENT_RANGE) { headers.insert(header::CONTENT_RANGE, value.clone()); }
    (fetched.status, headers, Bytes::from(fetched.data)).into_response()
}

async fn local(inbox: &Arc<crate::zalo::file_inbox::FileInbox>, file: Attachment) -> Option<Vec<u8>> {
    inbox.hydrate_drive(&file).await;
    let inbox = inbox.clone();
    tokio::time::timeout(LOCAL_TIMEOUT, tokio::task::spawn_blocking(move || inbox.read(&file)))
        .await.ok()?.ok()?.ok()
}

/// Kết quả mở tệp cục bộ theo khoảng: KHÔNG đọc nội dung vào RAM. `file` đã đặt sẵn tại đầu khoảng, `len` = số byte của khoảng (0 khi 416);
/// `head` = ≤64 byte đầu để nhận dạng định dạng. Thân phản hồi dựng bằng [`local_body`] (phát theo luồng).
struct LocalWindow { size: usize, head: Vec<u8>, window: Result<Option<(usize,usize)>,()>, file: std::fs::File, len: u64 }

/// Cỡ một khối đọc khi phát tệp cục bộ: đỉnh RAM mỗi yêu cầu chỉ cỡ này, không phụ thuộc cỡ tệp hay khoảng Range.
const LOCAL_CHUNK: usize = 256 * 1024;

async fn local_window(inbox: &Arc<crate::zalo::file_inbox::FileInbox>, file: Attachment, range_header: Option<HeaderValue>) -> Option<LocalWindow> {
    inbox.hydrate_drive(&file).await;
    let inbox = inbox.clone();
    tokio::time::timeout(LOCAL_TIMEOUT, tokio::task::spawn_blocking(move || -> Option<LocalWindow> {
        use std::io::{Read, Seek, SeekFrom};
        let (mut opened, len) = inbox.open_local(&file).ok()?;
        let size = len as usize;
        let window = range(range_header.as_ref(), size);
        let (start, end) = match window { Ok(Some((first,last))) => (first, last + 1), Ok(None) => (0, size), Err(()) => (0, 0) };
        let mut head = vec![0u8; size.min(64)];
        opened.read_exact(&mut head).ok()?;
        opened.seek(SeekFrom::Start(start as u64)).ok()?;
        Some(LocalWindow { size, head, window, file: opened, len: (end - start) as u64 })
    })).await.ok()?.ok()?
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
}
