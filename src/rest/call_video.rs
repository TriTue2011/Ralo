use std::{sync::Arc, time::Duration};
use axum::{extract::{FromRequestParts as _, Request, State, ws::{Message, WebSocket, WebSocketUpgrade}}, http::{HeaderMap, StatusCode, Uri, header}, response::{IntoResponse, Response}};
use super::{App, error};

fn query_param_uri(uri: &Uri, key: &str) -> Option<String> {
    let mut query = reqwest::Url::parse("http://loopback.invalid/").unwrap();
    query.set_query(uri.query());
    query.query_pairs().find(|(name, _)| name == key).map(|(_, value)| value.into_owned())
}

fn query_param(request: &Request, key: &str) -> Option<String> {
    query_param_uri(request.uri(), key)
}

fn parse_optional_call_id_uri(app: &App, caller: &str, path: &str, uri: &Uri) -> Result<Option<u32>, Response> {
    match query_param_uri(uri, "call_id").filter(|s| !s.is_empty()) {
        Some(id) => match id.parse::<u32>().ok().filter(|id| *id > 0) {
            Some(id) => Ok(Some(id)),
            None => {
                super::call_api::trace_rest_call(&app.zalo.trace, None, caller, path, StatusCode::BAD_REQUEST, Some("call_id_khong_hop_le"), "");
                Err(error(StatusCode::BAD_REQUEST, "call_id phai la so nguyen uint32"))
            }
        },
        None => Ok(None),
    }
}

fn parse_optional_call_id(app: &App, caller: &str, path: &str, request: &Request) -> Result<Option<u32>, Response> {
    parse_optional_call_id_uri(app, caller, path, request.uri())
}

fn subscribe_for_runtime<R>(
    runtime: &super::AccountRuntime,
    id: Option<u32>,
    caller: &str,
    path: &str,
    subscribe: impl FnOnce(&crate::calls::service::CallService, Option<u32>) -> Result<R, crate::calls::service::VideoViewError>,
) -> Result<R, Response> {
    let Some(calls) = runtime.call_service() else {
        super::call_api::trace_rest_call(&runtime.trace, None, caller, path, StatusCode::NOT_FOUND, Some("no_live_call"), "");
        return Err(error(StatusCode::NOT_FOUND, "no_live_call"));
    };
    let existing = super::call_api::existing_call_id_calls(&calls, id);
    match subscribe(&calls, id) {
        Ok(rx) => {
            super::call_api::trace_rest_call(&runtime.trace, existing, caller, path, StatusCode::OK, None, "");
            Ok(rx)
        }
        Err(crate::calls::service::VideoViewError::NoLiveCall) => {
            super::call_api::trace_rest_call(&runtime.trace, existing, caller, path, StatusCode::NOT_FOUND, Some("no_live_call"), "");
            Err(error(StatusCode::NOT_FOUND, "no_live_call"))
        }
        Err(crate::calls::service::VideoViewError::NoVideo) => {
            super::call_api::trace_rest_call(&runtime.trace, existing, caller, path, StatusCode::CONFLICT, Some("chua_co_hinh"), "");
            Err(error(StatusCode::CONFLICT, "chua_co_hinh"))
        }
        Err(crate::calls::service::VideoViewError::TooManyViewers) => {
            super::call_api::trace_rest_call(&runtime.trace, existing, caller, path, StatusCode::TOO_MANY_REQUESTS, Some("qua_nhieu_nguoi_xem"), "");
            Err(error(StatusCode::TOO_MANY_REQUESTS, "qua_nhieu_nguoi_xem"))
        }
    }
}

fn mjpeg_response(rx: crate::calls::media::VideoViewer) -> Response {
    mjpeg_response_with(rx, false, None)
}

fn mjpeg_response_with(
    rx: crate::calls::media::VideoViewer,
    end_on_stale: bool,
    idle_timeout: Option<Duration>,
) -> Response {
    let stream = futures_util::stream::unfold(
        (rx, true, end_on_stale, idle_timeout),
        |(mut rx, mut first, end_on_stale, idle_timeout)| async move {
            loop {
                // Cuộc gọi đã kết thúc (Pictures đóng) hoặc phiên preview đã đóng: kết thúc luồng ngay, không chờ khung mới.
                if rx.is_closed() {
                    return None;
                }
                let picture = if first {
                    first = false;
                    rx.borrow_and_update().clone()
                } else {
                    let changed = match idle_timeout {
                        Some(timeout) => match tokio::time::timeout(timeout, rx.changed()).await {
                            Ok(result) => result,
                            Err(_) => return None,
                        },
                        None => rx.changed().await,
                    };
                    if changed.is_err() {
                        return None;
                    }
                    rx.borrow_and_update().clone()
                };
                if rx.is_closed() {
                    return None;
                }
                let Some(picture) = picture else { continue };
                if picture.at.elapsed() > crate::calls::video::FRESH {
                    if end_on_stale {
                        return None;
                    }
                    continue;
                }
                let mut part = format!("--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n", picture.jpeg.len()).into_bytes();
                part.extend_from_slice(&picture.jpeg);
                part.extend_from_slice(b"\r\n");
                return Some((Ok::<_, std::io::Error>(part), (rx, first, end_on_stale, idle_timeout)));
            }
        },
    );
    (
        [
            (header::CONTENT_TYPE, "multipart/x-mixed-replace;boundary=frame"),
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        axum::body::Body::from_stream(stream),
    ).into_response()
}

async fn snapshot_with(
    app: Arc<App>,
    request: Request,
    read: impl FnOnce(&crate::calls::service::CallService, Option<u32>) -> Option<Option<Vec<u8>>>,
) -> Response {
    let caller = super::call_api::caller_kind(&app, request.headers());
    let path = request.uri().path().to_owned();
    if !super::authenticated(&app, request.headers()) {
        super::call_api::trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::UNAUTHORIZED, Some("chua_dang_nhap_app"), "");
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let id = match parse_optional_call_id(&app, caller, &path, &request) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let Some(calls) = app.zalo.call_service() else {
        super::call_api::trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::NOT_FOUND, Some("no_live_call"), "");
        return error(StatusCode::NOT_FOUND, "no_live_call");
    };
    match read(&calls, id) {
        Some(Some(jpeg)) => ([(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "no-store")], jpeg).into_response(),
        Some(None) => (StatusCode::NO_CONTENT, [(header::CACHE_CONTROL, "no-store")]).into_response(),
        None => {
            let existing = super::call_api::existing_call_id_calls(&calls, id);
            super::call_api::trace_rest_call(&app.zalo.trace, existing, caller, &path, StatusCode::NOT_FOUND, Some("no_live_call"), "");
            error(StatusCode::NOT_FOUND, "no_live_call")
        }
    }
}

pub(super) async fn snapshot(State(app): State<Arc<App>>, request: Request) -> Response {
    snapshot_with(app, request, |calls, id| calls.video_snapshot(id)).await
}

pub(super) async fn self_snapshot(State(app): State<Arc<App>>, request: Request) -> Response {
    snapshot_with(app, request, |calls, id| calls.self_video_snapshot(id)).await
}

fn subscribe_video_request<R>(
    app: &App,
    headers: &HeaderMap,
    uri: &Uri,
    by_token: impl Fn(&crate::calls::service::CallService, &str) -> Option<R>,
    by_call: impl FnOnce(&crate::calls::service::CallService, Option<u32>) -> Result<R, crate::calls::service::VideoViewError>,
) -> Result<(R, bool), Response> {
    let caller = super::call_api::caller_kind(app, headers);
    let path = uri.path().to_owned();
    let token = query_param_uri(uri, "token").unwrap_or_default();
    if !token.is_empty() {
        // Đường xem hình xác thực bằng token riêng của cuộc gọi (như audio out/tap): tìm token ở MỌI tài khoản,
        // hoặc đúng tài khoản nếu có ?account=.
        let runtimes = {
            let accounts = app.accounts.lock().unwrap();
            if let Some(uid) = super::account_registry::query_account(uri) {
                match accounts.select(&uid) {
                    Ok(runtime) => vec![runtime],
                    Err(_) => {
                        super::call_api::trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::NOT_FOUND, Some("token_khong_hop_le"), "");
                        return Err(error(StatusCode::NOT_FOUND, "token_khong_hop_le"));
                    }
                }
            } else {
                accounts.runtimes().cloned().collect::<Vec<_>>()
            }
        };
        let Some((trace, rx)) = runtimes.iter().find_map(|runtime| {
            runtime.call_service().and_then(|calls| by_token(&calls, &token).map(|rx| (runtime.trace.clone(), rx)))
        }) else {
            super::call_api::trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::NOT_FOUND, Some("token_khong_hop_le"), "");
            return Err(error(StatusCode::NOT_FOUND, "token_khong_hop_le"));
        };
        super::call_api::trace_rest_call(&trace, None, caller, &path, StatusCode::OK, None, "");
        Ok((rx, true))
    } else {
        if !super::authenticated(app, headers) {
            super::call_api::trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::UNAUTHORIZED, Some("chua_dang_nhap_app"), "");
            return Err(error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"));
        }
        let id = parse_optional_call_id_uri(app, caller, &path, uri)?;
        let runtime = {
            let accounts = app.accounts.lock().unwrap();
            if let Some(uid) = super::account_registry::query_account(uri) {
                match accounts.select(&uid) {
                    Ok(runtime) => runtime,
                    Err(resp) => {
                        super::call_api::trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::NOT_FOUND, Some("khong_ro_tai_khoan"), "");
                        return Err(resp);
                    }
                }
            } else {
                accounts.default().clone()
            }
        };
        let rx = subscribe_for_runtime(&runtime, id, caller, &path, by_call)?;
        Ok((rx, false))
    }
}

pub(super) async fn view(State(app): State<Arc<App>>, request: Request) -> Response {
    let (rx, has_token) = match subscribe_video_request(
        &app,
        request.headers(),
        request.uri(),
        |calls, token| calls.subscribe_video(token),
        |calls, cid| calls.subscribe_video_for_call(cid),
    ) {
        Ok(res) => res,
        Err(resp) => return resp,
    };
    if !has_token {
        mjpeg_response(rx)
    } else {
        // Trả slot của luồng dùng token khi nguồn không còn phát ảnh.
        mjpeg_response_with(rx, false, Some(crate::calls::video::FRESH))
    }
}

/// Đóng gói khung video thô (Annex-B) thành gói nhị phân WebSocket 10-byte header khớp `static/zalo/video-ws.js`.
pub(crate) fn encode_ws_video_frame(frame: &crate::calls::video::RawVideoFrame, seq: u32) -> Vec<u8> {
    let mut packet = Vec::with_capacity(10usize.saturating_add(frame.annexb.len()));
    packet.push(0x52u8);
    packet.push(u8::from(frame.key) | ((frame.codec & 0x07u8) << 1));
    packet.extend_from_slice(&frame.timestamp_90k.to_be_bytes());
    packet.extend_from_slice(&seq.to_be_bytes());
    packet.extend_from_slice(&frame.annexb);
    packet
}

const WS_SEND_TIMEOUT: Duration = Duration::from_secs(5);

async fn ws_send_with_timeout(socket: &mut WebSocket, msg: Message) -> bool {
    matches!(
        tokio::time::timeout(WS_SEND_TIMEOUT, socket.send(msg)).await,
        Ok(Ok(()))
    )
}

async fn stream_ws_video(mut socket: WebSocket, mut viewer: crate::calls::media::RawVideoViewer) {
    let mut seq: u32 = 0u32;
    let mut need_key = true;
    if viewer.is_closed() {
        let _ = tokio::time::timeout(WS_SEND_TIMEOUT, socket.send(Message::Close(None))).await;
        return;
    }
    for frame in viewer.take_initial() {
        if viewer.is_closed() {
            let _ = tokio::time::timeout(WS_SEND_TIMEOUT, socket.send(Message::Close(None))).await;
            return;
        }
        if need_key && !frame.key {
            continue;
        }
        need_key = false;
        let bytes = encode_ws_video_frame(&frame, seq);
        seq = seq.wrapping_add(1u32);
        if !ws_send_with_timeout(&mut socket, Message::Binary(bytes.into())).await {
            return;
        }
    }
    loop {
        tokio::select! {
            res = viewer.recv() => {
                match res {
                    Ok(frame) => {
                        if need_key && !frame.key {
                            continue;
                        }
                        need_key = false;
                        let bytes = encode_ws_video_frame(&frame, seq);
                        seq = seq.wrapping_add(1u32);
                        if !ws_send_with_timeout(&mut socket, Message::Binary(bytes.into())).await {
                            return;
                        }
                    }
                    Err(crate::calls::media::RawViewerErr::Lagged) => {
                        need_key = true;
                    }
                    Err(crate::calls::media::RawViewerErr::Closed) => {
                        let _ = tokio::time::timeout(WS_SEND_TIMEOUT, socket.send(Message::Close(None))).await;
                        break;
                    }
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    None | Some(Ok(Message::Close(_))) | Some(Err(_)) => break,
                    Some(Ok(Message::Ping(p))) => {
                        if !ws_send_with_timeout(&mut socket, Message::Pong(p)).await {
                            return;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

pub(super) async fn ws(State(app): State<Arc<App>>, request: Request) -> Response {
    let (mut parts, _body) = request.into_parts();
    let viewer = match subscribe_video_request(
        &app,
        &parts.headers,
        &parts.uri,
        |calls, token| calls.subscribe_video_raw(token),
        |calls, cid| calls.subscribe_video_raw_for_call(cid),
    ) {
        Ok((viewer, _)) => viewer,
        Err(resp) => return resp,
    };
    let ws = match WebSocketUpgrade::from_request_parts(&mut parts, &app).await {
        Ok(ws) => ws,
        Err(rejection) => return rejection.into_response(),
    };
    ws.on_upgrade(|socket| stream_ws_video(socket, viewer))
}

pub(super) async fn self_view(State(app): State<Arc<App>>, request: Request) -> Response {
    let caller = super::call_api::caller_kind(&app, request.headers());
    let path = request.uri().path().to_owned();
    if !super::authenticated(&app, request.headers()) {
        super::call_api::trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::UNAUTHORIZED, Some("chua_dang_nhap_app"), "");
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let id = match parse_optional_call_id(&app, caller, &path, &request) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let rx = match subscribe_for_runtime(&app.zalo, id, caller, &path, |calls, cid| calls.subscribe_self_video_for_call(cid)) {
        Ok(rx) => rx,
        Err(resp) => return resp,
    };
    mjpeg_response_with(rx, true, Some(Duration::from_millis(900)))
}

#[cfg(test)]
mod tests {
    use std::{sync::{Arc, Mutex}, time::Duration};
    use axum::{Router, body::Body, http::{Request as HttpRequest, StatusCode, header}, routing::get, Json};
    use futures_util::StreamExt;
    use serde_json::{Value, json};
    use tower::ServiceExt;

    use super::super::{router_with_call_transport, tests::{login_ok, send}};
    use crate::{
        calls::{CallRole, MediaError, MediaEvent, MediaOptions, MediaTransport, RelayInfo, browser_cam::BrowserFeed, media::VideoPicture},
        storage::write_private_atomic,
        test_support::{FakeZalo, Fixture},
        zalo::http::ZaloEndpoints,
    };

    const CALL_KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";

    struct FakeSelfMedia {
        feed: Arc<BrowserFeed>,
        active: Mutex<bool>,
    }
    impl Default for FakeSelfMedia {
        fn default() -> Self {
            Self { feed: BrowserFeed::new(), active: Mutex::new(false) }
        }
    }
    impl MediaTransport for FakeSelfMedia {
        fn start(&self, _: u32, _: &RelayInfo, _: CallRole, _: MediaOptions, _: tokio::sync::mpsc::UnboundedSender<MediaEvent>) -> Result<(), MediaError> { Ok(()) }
        fn send_init(&self, _: u32) -> Result<(), MediaError> { Ok(()) }
        fn set_hold_media(&self, _: u32, _: bool) -> Result<(), MediaError> { Ok(()) }
        fn send_audio(&self, _: u32, _: &[u8]) -> Result<(), MediaError> { Ok(()) }
        fn stop(&self, _: u32) -> Result<(), MediaError> {
            *self.active.lock().unwrap() = false;
            self.feed.clear_preview();
            Ok(())
        }
        fn self_video_snapshot(&self, _: u32) -> Option<Option<Vec<u8>>> {
            if !*self.active.lock().unwrap() { return Some(None); }
            Some(self.feed.latest_preview())
        }
        fn subscribe_self_video(&self, _: u32) -> Option<crate::calls::media::VideoViewer> {
            if !*self.active.lock().unwrap() { return None; }
            self.feed.subscribe_preview()
        }
    }

    fn call_envelope(data: Value) -> Value {
        json!({"error_code": 0, "data": crate::zalo::crypto::session_encrypt(CALL_KEY, &json!({"error_code": 0, "data": data})).unwrap()})
    }

    #[tokio::test]
    async fn self_snapshot_and_self_view_cover_auth_validation_live_frames_and_end() {
        let allocated = json!({"sessId": "synthetic-session", "fromId": 11u32, "toId": 22u32,
            "servers": [{"rtpaddr": "127.0.0.1:4200", "rtcpaddr": "127.0.0.1:4201"}]});
        let server = FakeZalo::spawn(
            Router::new()
                .route("/api/voicecall/requestcall", get(move || {
                    let allocated = allocated.clone();
                    async move { Json(call_envelope(allocated)) }
                }))
                .route("/api/voicecall/{*path}", get(|| async { Json(call_envelope(json!({"ok": true}))) })),
        ).await;
        let root = Fixture::new();
        write_private_atomic(
            &root.0.join("session.json"),
            br#"{"zpw_sek":"fake-cookie","zpw_enk":"MDEyMzQ1Njc4OWFiY2RlZg==","uid":"fake-own","client":"pc","device_id":"synthetic-device"}"#,
        ).unwrap();
        let media = Arc::new(FakeSelfMedia::default());
        let app = router_with_call_transport(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(server.addr), Some(media.clone()));

        assert_eq!(send(&app, "GET", "/api/call/video/self/snapshot", "", "").await.0, 401);
        assert_eq!(send(&app, "GET", "/api/call/video/self/view", "", "").await.0, 401);

        let cookie = login_ok(&app).await;
        assert_eq!(send(&app, "GET", "/api/call/video/self/snapshot?call_id=0", &cookie, "").await.0, 400);
        assert_eq!(send(&app, "GET", "/api/call/video/self/view?call_id=abc", &cookie, "").await.0, 400);
        let (code, _, body) = send(&app, "GET", "/api/call/video/self/snapshot", &cookie, "").await;
        assert_eq!((code, body), (404, json!({"error": "no_live_call"})));
        let (code, _, body) = send(&app, "GET", "/api/call/video/self/view", &cookie, "").await;
        assert_eq!((code, body), (404, json!({"error": "no_live_call"})));

        let (code, _, requested) = send(&app, "POST", "/api/call/request", &cookie, r#"{"callee_id":"synthetic-peer","srtp":"off"}"#).await;
        assert_eq!(code, 200);
        let id = requested["call_id"].as_u64().unwrap() as u32;

        let snap_uri = format!("/api/call/video/self/snapshot?call_id={id}");
        let view_uri = format!("/api/call/video/self/view?call_id={id}");

        let pre_snap = app.clone().oneshot(HttpRequest::builder().uri(&snap_uri).header(header::COOKIE, &cookie).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(pre_snap.status(), StatusCode::NO_CONTENT);
        assert_eq!(pre_snap.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(send(&app, "GET", &view_uri, &cookie, "").await.0, 409);

        *media.active.lock().unwrap() = true;
        assert_eq!(send(&app, "GET", &snap_uri, &cookie, "").await.0, 204);

        let frame = vec![0xFF, 0xD8, 0x42, 0xFF, 0xD9];
        media.feed.push(&frame).unwrap();

        let live_snap = app.clone().oneshot(HttpRequest::builder().uri(&snap_uri).header(header::COOKIE, &cookie).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(live_snap.status(), StatusCode::OK);
        assert_eq!(live_snap.headers()[header::CONTENT_TYPE], "image/jpeg");
        assert_eq!(live_snap.headers()[header::CACHE_CONTROL], "no-store");
        let snap_bytes = axum::body::to_bytes(live_snap.into_body(), usize::MAX).await.unwrap();
        assert_eq!(snap_bytes.as_ref(), frame.as_slice());

        let live_view = app.clone().oneshot(HttpRequest::builder().uri(&view_uri).header(header::COOKIE, &cookie).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(live_view.status(), StatusCode::OK);
        assert_eq!(live_view.headers()[header::CONTENT_TYPE], "multipart/x-mixed-replace;boundary=frame");
        assert_eq!(live_view.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(live_view.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        let mut stream = live_view.into_body().into_data_stream();
        let first = tokio::time::timeout(Duration::from_secs(1), stream.next()).await.unwrap().unwrap().unwrap();
        assert!(first.starts_with(b"--frame\r\nContent-Type: image/jpeg\r\nContent-Length: 5\r\n\r\n"));
        assert!(first.ends_with(&[0xFF, 0xD8, 0x42, 0xFF, 0xD9, b'\r', b'\n']));

        media.feed.clear_preview();
        assert!(tokio::time::timeout(Duration::from_secs(1), stream.next()).await.unwrap().is_none());

        assert_eq!(send(&app, "POST", "/api/call/end", &cookie, json!({"call_id": id}).to_string()).await.0, 200);
        assert_eq!(send(&app, "GET", &snap_uri, &cookie, "").await.0, 404);
        assert_eq!(send(&app, "GET", &view_uri, &cookie, "").await.0, 404);
    }

    #[tokio::test]
    async fn mjpeg_stream_ends_within_one_second_when_pictures_close_while_arc_alive() {
        let pictures = crate::calls::video::Pictures::new();
        let viewer = pictures.subscribe().unwrap();
        assert_eq!(pictures.viewer_count(), 1);
        let response = super::mjpeg_response(viewer);
        let mut stream = response.into_body().into_data_stream();
        // Chưa có khung: luồng đang chờ khung mới. Đóng Pictures (như khi cuộc gọi end) phải kết thúc luồng ngay.
        let pending = tokio::time::timeout(Duration::from_millis(100), stream.next()).await;
        assert!(pending.is_err());
        pictures.close();
        assert!(tokio::time::timeout(Duration::from_secs(1), stream.next()).await.unwrap().is_none());
        drop(stream);
        assert_eq!(pictures.viewer_count(), 0);
    }

    #[tokio::test]
    async fn mjpeg_viewer_survives_picture_gap_and_delivers_25fps_over_same_http_stream() {
        let pictures = crate::calls::video::Pictures::new();
        let viewer = pictures.subscribe().unwrap();
        let response = super::mjpeg_response(viewer);
        let mut stream = response.into_body().into_data_stream();

        let publish = |byte| {
            pictures.output.send_replace(Some(VideoPicture {
                jpeg: Arc::new(vec![0xff, 0xd8, byte, 0xff, 0xd9]),
                at: std::time::Instant::now(),
            }));
        };
        publish(1);
        assert!(tokio::time::timeout(Duration::from_secs(1), stream.next()).await.unwrap().unwrap().unwrap().ends_with(&[0xff, 0xd9, b'\r', b'\n']));

        assert_eq!(pictures.viewer_count(), 1);
        pictures.output.send_replace(None);
        let gap = tokio::time::timeout(crate::calls::video::FRESH + Duration::from_millis(200), stream.next()).await;
        assert!(gap.is_err(), "stream should remain open through a long image gap");
        assert_eq!(pictures.viewer_count(), 1, "the HTTP viewer must remain registered during the gap");

        publish(2);
        assert!(tokio::time::timeout(Duration::from_secs(1), stream.next()).await.unwrap().unwrap().unwrap().ends_with(&[0xff, 0xd9, b'\r', b'\n']));
        let start = tokio::time::Instant::now();
        for i in 0..6 {
            tokio::time::sleep(Duration::from_millis(40)).await;
            publish(3 + i);
            let frame = tokio::time::timeout(Duration::from_millis(150), stream.next()).await.unwrap().unwrap().unwrap();
            assert!(frame.ends_with(&[0xff, 0xd9, b'\r', b'\n']));
        }
        assert!(start.elapsed() < Duration::from_millis(700), "expected six fresh HTTP frames near 25 fps");
        pictures.close();
        assert!(tokio::time::timeout(Duration::from_secs(1), stream.next()).await.unwrap().is_none());
        assert_eq!(pictures.viewer_count(), 0);
    }

    #[tokio::test]
    async fn self_view_ends_if_cleared_or_stale_before_first_body_poll() {
        for stale in [false, true] {
            let (tx, rx) = tokio::sync::watch::channel(Some(VideoPicture {
                jpeg: Arc::new(vec![0xff, 0xd8, 0xff, 0xd9]),
                at: std::time::Instant::now() - crate::calls::video::FRESH - Duration::from_secs(1),
            }));
            let response = super::mjpeg_response_with(
                crate::calls::media::VideoViewer::standalone(rx),
                true,
                Some(Duration::from_millis(900)),
            );
            if !stale { tx.send_replace(None); }
            let mut stream = response.into_body().into_data_stream();
            assert!(tokio::time::timeout(Duration::from_secs(1), stream.next()).await.unwrap().is_none());
            assert_eq!(tx.receiver_count(), 0, "EOF must release preview slot");
        }
    }

    #[tokio::test]
    async fn self_view_ends_within_one_second_on_clear_and_idle() {
        let allocated = json!({"sessId": "synthetic-session", "fromId": 11u32, "toId": 22u32,
            "servers": [{"rtpaddr": "127.0.0.1:4200", "rtcpaddr": "127.0.0.1:4201"}]});
        let server = FakeZalo::spawn(
            Router::new()
                .route("/api/voicecall/requestcall", get(move || {
                    let allocated = allocated.clone();
                    async move { Json(call_envelope(allocated)) }
                }))
                .route("/api/voicecall/{*path}", get(|| async { Json(call_envelope(json!({"ok": true}))) })),
        ).await;
        let root = Fixture::new();
        write_private_atomic(
            &root.0.join("session.json"),
            br#"{"zpw_sek":"fake-cookie","zpw_enk":"MDEyMzQ1Njc4OWFiY2RlZg==","uid":"fake-own","client":"pc","device_id":"synthetic-device"}"#,
        ).unwrap();
        let media = Arc::new(FakeSelfMedia::default());
        let app = router_with_call_transport(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(server.addr), Some(media.clone()));

        let cookie = login_ok(&app).await;
        let (code, _, requested) = send(&app, "POST", "/api/call/request", &cookie, r#"{"callee_id":"synthetic-peer","srtp":"off"}"#).await;
        assert_eq!(code, 200);
        let id = requested["call_id"].as_u64().unwrap() as u32;
        let view_uri = format!("/api/call/video/self/view?call_id={id}");

        *media.active.lock().unwrap() = true;
        let frame = vec![0xFF, 0xD8, 0x42, 0xFF, 0xD9];
        media.feed.push(&frame).unwrap();

        let cleared_view = app.clone().oneshot(HttpRequest::builder().uri(&view_uri).header(header::COOKIE, &cookie).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(cleared_view.status(), StatusCode::OK);
        let mut cleared_stream = cleared_view.into_body().into_data_stream();
        assert!(tokio::time::timeout(Duration::from_secs(1), cleared_stream.next()).await.unwrap().unwrap().unwrap().ends_with(&[0xFF, 0xD8, 0x42, 0xFF, 0xD9, b'\r', b'\n']));
        media.feed.clear_preview();
        assert!(tokio::time::timeout(Duration::from_secs(1), cleared_stream.next()).await.unwrap().is_none());
        drop(cleared_stream);

        media.feed.push(&frame).unwrap();
        let idle_view = app.clone().oneshot(HttpRequest::builder().uri(&view_uri).header(header::COOKIE, &cookie).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(idle_view.status(), StatusCode::OK);
        let mut idle_stream = idle_view.into_body().into_data_stream();
        assert!(tokio::time::timeout(Duration::from_secs(1), idle_stream.next()).await.unwrap().unwrap().unwrap().ends_with(&[0xFF, 0xD8, 0x42, 0xFF, 0xD9, b'\r', b'\n']));
        assert!(tokio::time::timeout(Duration::from_secs(1), idle_stream.next()).await.unwrap().is_none());
    }

    async fn setup_self_view_test() -> (FakeZalo, Fixture, Router, Arc<FakeSelfMedia>, String, String) {
        let allocated = json!({"sessId": "synthetic-session", "fromId": 11u32, "toId": 22u32,
            "servers": [{"rtpaddr": "127.0.0.1:4200", "rtcpaddr": "127.0.0.1:4201"}]});
        let server = FakeZalo::spawn(
            Router::new()
                .route("/api/voicecall/requestcall", get(move || {
                    let allocated = allocated.clone();
                    async move { Json(call_envelope(allocated)) }
                }))
                .route("/api/voicecall/{*path}", get(|| async { Json(call_envelope(json!({"ok": true}))) })),
        ).await;
        let root = Fixture::new();
        write_private_atomic(
            &root.0.join("session.json"),
            br#"{"zpw_sek":"fake-cookie","zpw_enk":"MDEyMzQ1Njc4OWFiY2RlZg==","uid":"fake-own","client":"pc","device_id":"synthetic-device"}"#,
        ).unwrap();
        let media = Arc::new(FakeSelfMedia::default());
        let app = router_with_call_transport(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(server.addr), Some(media.clone()));
        let cookie = login_ok(&app).await;
        let (code, _, requested) = send(&app, "POST", "/api/call/request", &cookie, r#"{"callee_id":"synthetic-peer","srtp":"off"}"#).await;
        assert_eq!(code, 200);
        let id = requested["call_id"].as_u64().unwrap() as u32;
        let view_uri = format!("/api/call/video/self/view?call_id={id}");
        (server, root, app, media, cookie, view_uri)
    }

    #[tokio::test]
    async fn self_view_ends_after_clear_even_if_frame_pushed_before_poll() {
        let (_server, _root, app, media, cookie, view_uri) = setup_self_view_test().await;
        *media.active.lock().unwrap() = true;
        let frame1 = vec![0xFF, 0xD8, 0x11, 0xFF, 0xD9];
        let frame2 = vec![0xFF, 0xD8, 0x22, 0xFF, 0xD9];
        media.feed.push(&frame1).unwrap();

        let started_view = app.clone().oneshot(HttpRequest::builder().uri(&view_uri).header(header::COOKIE, &cookie).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(started_view.status(), StatusCode::OK);
        let mut started_stream = started_view.into_body().into_data_stream();
        let first = tokio::time::timeout(Duration::from_secs(1), started_stream.next()).await.unwrap().unwrap().unwrap();
        assert!(first.ends_with(&[0xFF, 0xD8, 0x11, 0xFF, 0xD9, b'\r', b'\n']));

        let unpolled_view = app.clone().oneshot(HttpRequest::builder().uri(&view_uri).header(header::COOKIE, &cookie).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(unpolled_view.status(), StatusCode::OK);
        let mut unpolled_stream = unpolled_view.into_body().into_data_stream();

        let _fillers: Vec<_> = (0..6).map(|_| media.feed.subscribe_preview().unwrap()).collect();
        assert_eq!(send(&app, "GET", &view_uri, &cookie, "").await.0, 409);

        media.feed.clear_preview();
        media.feed.push(&frame2).unwrap();

        assert!(tokio::time::timeout(Duration::from_secs(1), started_stream.next()).await.unwrap().is_none());
        assert!(tokio::time::timeout(Duration::from_secs(1), unpolled_stream.next()).await.unwrap().is_none());

        let fresh_view = app.clone().oneshot(HttpRequest::builder().uri(&view_uri).header(header::COOKIE, &cookie).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(fresh_view.status(), StatusCode::OK);
        let mut fresh_stream = fresh_view.into_body().into_data_stream();
        let fresh_first = tokio::time::timeout(Duration::from_secs(1), fresh_stream.next()).await.unwrap().unwrap().unwrap();
        assert!(fresh_first.ends_with(&[0xFF, 0xD8, 0x22, 0xFF, 0xD9, b'\r', b'\n']));
    }

    #[tokio::test]
    async fn self_view_waits_for_first_frame_arriving_within_900ms() {
        let (_server, _root, app, media, cookie, view_uri) = setup_self_view_test().await;
        *media.active.lock().unwrap() = true;

        let view = app.clone().oneshot(HttpRequest::builder().uri(&view_uri).header(header::COOKIE, &cookie).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(view.status(), StatusCode::OK);
        let mut stream = view.into_body().into_data_stream();

        let mut next = Box::pin(stream.next());
        assert!(tokio::time::timeout(Duration::from_millis(80), &mut next).await.is_err());

        let frame = vec![0xFF, 0xD8, 0x77, 0xFF, 0xD9];
        media.feed.push(&frame).unwrap();
        let first = tokio::time::timeout(Duration::from_millis(800), next).await.unwrap().unwrap().unwrap();
        assert!(first.starts_with(b"--frame\r\nContent-Type: image/jpeg\r\nContent-Length: 5\r\n\r\n"));
        assert!(first.ends_with(&[0xFF, 0xD8, 0x77, 0xFF, 0xD9, b'\r', b'\n']));

        assert!(tokio::time::timeout(Duration::from_secs(1), stream.next()).await.unwrap().is_none());
    }

    #[test]
    fn encode_ws_video_frame_packs_10_byte_header_and_annexb() {
        let key_frame = crate::calls::video::RawVideoFrame {
            codec: 1,
            key: true,
            timestamp_90k: 0x1122_3344,
            annexb: Arc::new(vec![0x00, 0x00, 0x00, 0x01, 0x67, 0x42]),
        };
        let encoded = super::encode_ws_video_frame(&key_frame, 0x5566_7788);
        assert_eq!(encoded.len(), 16);
        assert_eq!(encoded[0], 0x52);
        assert_eq!(encoded[1], 0x03);
        assert_eq!(&encoded[2..6], &[0x11, 0x22, 0x33, 0x44]);
        assert_eq!(&encoded[6..10], &[0x55, 0x66, 0x77, 0x88]);
        assert_eq!(&encoded[10..], &[0x00, 0x00, 0x00, 0x01, 0x67, 0x42]);

        let delta_hevc = crate::calls::video::RawVideoFrame {
            codec: 2,
            key: false,
            timestamp_90k: 90_000,
            annexb: Arc::new(vec![0x00, 0x00, 0x01, 0x02]),
        };
        let encoded_hevc = super::encode_ws_video_frame(&delta_hevc, 42);
        assert_eq!(encoded_hevc[0], 0x52);
        assert_eq!(encoded_hevc[1], 0x04);
        assert_eq!(&encoded_hevc[2..6], &90_000u32.to_be_bytes());
        assert_eq!(&encoded_hevc[6..10], &42u32.to_be_bytes());
        assert_eq!(&encoded_hevc[10..], &[0x00, 0x00, 0x01, 0x02]);
    }

    #[tokio::test]
    async fn ws_video_route_enforces_auth_validation_pin_and_static_assets() {
        let (_server, _root, app, _media, cookie, _view_uri) = setup_self_view_test().await;

        assert_eq!(send(&app, "GET", "/api/call/video/ws", "", "").await.0, 401);
        let (code, _, body) = send(&app, "GET", "/api/call/video/ws?token=synthetic-invalid", "", "").await;
        assert_eq!((code, body), (404, json!({"error": "token_khong_hop_le"})));
        assert_eq!(send(&app, "GET", "/api/call/video/ws?call_id=0", &cookie, "").await.0, 400);
        assert_eq!(send(&app, "GET", "/api/call/video/ws?call_id=abc", &cookie, "").await.0, 400);
        let (code, _, body) = send(&app, "GET", "/api/call/video/ws", &cookie, "").await;
        assert_eq!((code, body), (409, json!({"error": "chua_co_hinh"})));

        for asset_path in ["/ui/video-ws.js", "/ui/mic-worklet.js"] {
            let unauth = app.clone().oneshot(HttpRequest::builder().uri(asset_path).body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);
            let ok = app.clone().oneshot(HttpRequest::builder().uri(asset_path).header(header::COOKIE, &cookie).body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(ok.status(), StatusCode::OK);
            assert_eq!(ok.headers()[header::CONTENT_TYPE], "text/javascript");
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let ws_server = tokio::spawn({
            let app = app.clone();
            async move {
                axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>()).await.unwrap();
            }
        });
        match tokio_tungstenite::connect_async(format!("ws://{addr}/api/call/video/ws")).await {
            Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => assert_eq!(resp.status().as_u16(), 401),
            other => panic!("expected 401 HTTP rejection on unauthenticated ws, got {other:?}"),
        }
        match tokio_tungstenite::connect_async(format!("ws://{addr}/api/call/video/ws?token=synthetic-invalid")).await {
            Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => assert_eq!(resp.status().as_u16(), 404),
            other => panic!("expected 404 HTTP rejection on invalid token ws, got {other:?}"),
        }
        ws_server.abort();

        let pin_root = Fixture::new();
        let pin_app = super::super::router(pin_root.config(&[("ZALO_PC_APP_PIN", "fake-pin")]).unwrap());
        let pin_cookie = login_ok(&pin_app).await;
        let (code, _, body) = send(&pin_app, "GET", "/api/call/video/ws", &pin_cookie, "").await;
        assert_eq!((code, body), (423, json!({"error": "privacy_locked"})));
        let (code, _, body) = send(&pin_app, "GET", "/api/call/video/ws?token=&token=1&call_id=7", &pin_cookie, "").await;
        assert_eq!((code, body), (423, json!({"error": "privacy_locked"})));
        let (code, _, body) = send(&pin_app, "GET", "/api/call/video/ws?token=synthetic-invalid", "", "").await;
        assert_eq!((code, body), (404, json!({"error": "token_khong_hop_le"})));
    }
}
