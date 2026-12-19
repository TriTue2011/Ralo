//! HTTPS tự ký TRÊN CÙNG CỔNG với HTTP (chủ máy 23/11: mic/webcam USB của trình duyệt chỉ chạy ở ngữ cảnh an toàn — HTTPS hoặc localhost).
//! Byte đầu của kết nối là 0x16 (TLS ClientHello) ⇒ bắt tay TLS; còn lại ⇒ HTTP thường như trước. Chứng chỉ tự sinh một lần, lưu ở
//! `<data>/tls/` (DER, quyền 0600); trình duyệt hỏi tin cậy MỘT lần rồi `getUserMedia` dùng được. Tắt bằng `ZALO_PC_HTTPS=0`.
use std::{future::Future, net::SocketAddr, path::{Path, PathBuf}, sync::Arc, time::Duration};

use axum::{extract::{ConnectInfo, Request}, http::{header, uri::Authority, Method}, middleware::{self, Next}, response::{IntoResponse, Redirect}, Extension, Router};
use hyper_util::{rt::{TokioExecutor, TokioIo, TokioTimer}, server::conn::auto::Builder, service::TowerToHyperService};
use rustls::{pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer}, ServerConfig};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

const TLS_HELLO: u8 = 0x16;
/// Trần số kết nối đồng thời (mỗi kết nối = 1 task + 1 fd); vượt trần thì đóng kết nối mới ngay thay vì tạo task vô hạn.
const MAX_CONNECTIONS: usize = 2048;

pub(crate) fn tls_dir() -> PathBuf {
    let data = std::env::var("ZALO_PC_DATA_DIR").unwrap_or_else(|_| "./data".into());
    Path::new(&data).join("tls")
}

/// Tên/IP đưa vào chứng chỉ: localhost + `ZALO_PC_TLS_NAMES` (phẩy) + địa chỉ nghe nếu cụ thể.
fn alt_names(addr: SocketAddr) -> Vec<String> {
    let mut names: Vec<String> = ["localhost", "127.0.0.1", "::1"].into_iter().map(String::from).collect();
    for n in std::env::var("ZALO_PC_TLS_NAMES").unwrap_or_default().split(',') {
        let n = n.trim();
        if !n.is_empty() && !names.iter().any(|x| x == n) { names.push(n.to_owned()); }
    }
    if !addr.ip().is_unspecified() && !names.iter().any(|x| *x == addr.ip().to_string()) { names.push(addr.ip().to_string()); }
    names
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    file.write_all(bytes)
}

/// Đọc chứng chỉ đã lưu hoặc sinh mới (khoá ECDSA P-256, hạn 10 năm).
fn load_or_create(dir: &Path, names: Vec<String>) -> Result<(Vec<u8>, Vec<u8>), String> {
    let (cert_path, key_path) = (dir.join("cert.der"), dir.join("key.der"));
    if let (Ok(cert), Ok(key)) = (std::fs::read(&cert_path), std::fs::read(&key_path)) {
        if !cert.is_empty() && !key.is_empty() { return Ok((cert, key)); }
    }
    let mut params = rcgen::CertificateParams::new(names).map_err(|e| format!("tham số chứng chỉ: {e}"))?;
    params.distinguished_name.push(rcgen::DnType::CommonName, "zalo-rs (tự ký)");
    params.not_before = rcgen::date_time_ymd(2024, 1, 1);
    params.not_after = rcgen::date_time_ymd(2044, 1, 1);
    let key = rcgen::KeyPair::generate().map_err(|e| format!("sinh khoá: {e}"))?;
    let cert = params.self_signed(&key).map_err(|e| format!("ký chứng chỉ: {e}"))?;
    std::fs::create_dir_all(dir).map_err(|e| format!("tạo {}: {e}", dir.display()))?;
    let (cert_der, key_der) = (cert.der().to_vec(), key.serialize_der());
    write_private(&cert_path, &cert_der).and_then(|()| write_private(&key_path, &key_der)).map_err(|e| format!("lưu chứng chỉ: {e}"))?;
    Ok((cert_der, key_der))
}

pub(crate) fn acceptor(dir: &Path, addr: SocketAddr) -> Result<TlsAcceptor, String> {
    let (cert, key) = load_or_create(dir, alt_names(addr))?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = ServerConfig::builder_with_provider(provider).with_safe_default_protocol_versions().map_err(|e| format!("TLS: {e}"))?
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(cert)], PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key)))
        .map_err(|e| format!("TLS: {e}"))?;
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(config)))
}

pub(crate) fn enabled() -> bool {
    opt_out_enabled(&std::env::var("ZALO_PC_HTTPS").unwrap_or_default())
}

fn opt_out_enabled(value: &str) -> bool {
    !matches!(value.trim().to_ascii_lowercase().as_str(), "0" | "false" | "no" | "off")
}

fn redirect_enabled(https: bool, value: &str) -> bool {
    https && opt_out_enabled(value)
}

/// Chỉ nâng cấp điều hướng HTML trực tiếp; API/ingress/desktop và các luồng dữ liệu giữ nguyên HTTP.
fn navigation_target(request: &Request, peer: SocketAddr) -> Option<String> {
    let headers = request.headers();
    let path = request.uri().path();
    if request.method() != Method::GET || peer.ip().to_canonical().is_loopback()
        || headers.contains_key("x-ingress-path")
        || path == "/api" || path.starts_with("/api/")
        || ["/webhook", "/webhooks"].iter().any(|p| path.strip_prefix(p).is_some_and(|tail| tail.is_empty() || tail.starts_with('/')))
        || headers.contains_key("x-requested-with")
        // Sau reverse proxy (Cloudflare Tunnel, nginx…) proxy đã lo HTTPS phía trình duyệt; chuyển hướng ở đây sinh vòng lặp (Kiểm Định M1, 30/11).
        // Chỉ dùng header này để BỎ chuyển hướng — client tự gửi cũng chỉ làm mất nâng cấp, không mở được gì thêm.
        || ["x-forwarded-proto", "x-forwarded-for", "x-forwarded-host", "forwarded", "cf-visitor"].iter().any(|h| headers.contains_key(*h))
        || headers.contains_key(header::UPGRADE) || headers.contains_key("sec-websocket-key") {
        return None;
    }
    let accepts = |mime: &str| headers.get_all(header::ACCEPT).iter().filter_map(|v| v.to_str().ok())
        .any(|v| v.split(',').any(|part| part.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case(mime)));
    if !accepts("text/html") || accepts("text/event-stream") { return None; }
    // Khi có Fetch Metadata, fetch/XHR/tài nguyên nhúng không được nhầm thành điều hướng.
    if headers.get("sec-fetch-mode").is_some_and(|v| v != "navigate") { return None; }
    if headers.get("sec-fetch-dest").is_some_and(|v| !["document", "iframe", "frame"].iter().any(|dest| v == *dest)) { return None; }
    let host = headers.get(header::HOST)?.to_str().ok()?;
    let authority: Authority = host.parse().ok()?;
    if authority.host().is_empty() || host.contains('@')
        || (host.contains(':') && !host.ends_with(']') && authority.port_u16().is_none()) { return None; }
    Some(format!("https://{authority}{}", request.uri().path_and_query()?.as_str()))
}

/// Gắn chính sách theo kết nối thật, không tin X-Forwarded-Proto/Host do client tự gửi.
fn connection_app(app: Router, peer: SocketAddr, tls: bool, redirect: bool) -> Router {
    app.layer(middleware::from_fn(move |request: Request, next: Next| async move {
        if !tls && redirect {
            if let Some(target) = navigation_target(&request, peer) {
                // 308 nhưng không lưu cache quyết định phụ thuộc header ingress/Fetch Metadata.
                return ([(header::CACHE_CONTROL, "no-store")], Redirect::permanent(&target)).into_response();
            }
        }
        let mut response = next.run(request).await;
        if tls {
            for (name, value) in response.headers_mut().iter_mut() {
                if name != header::SET_COOKIE { continue; }
                let Ok(raw) = value.to_str() else { continue; };
                if raw.starts_with("zalo_pc_app=") && !raw.split(';').skip(1).any(|v| v.trim().eq_ignore_ascii_case("secure")) {
                    if let Ok(secure) = format!("{raw}; Secure").parse() { *value = secure; }
                }
            }
        }
        response
    })).layer(Extension(ConnectInfo(peer)))
}

/// Hạn đọc header của một yêu cầu HTTP/1: client gửi dở header rồi im lặng (slowloris) bị đóng sau chừng này. Chỉ tính lúc ĐỢI header
/// (kể cả lúc kết nối rảnh giữa hai yêu cầu); phản hồi đang phát (SSE, MJPEG, video), WebSocket đã nâng cấp và tải lên đang đọc thân KHÔNG bị tính.
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(20);
/// Sau khi nhận lệnh dừng: chờ các kết nối đang xử lý xong tối đa chừng này rồi thoát (nhỏ hơn 10 giây mặc định của `docker stop`).
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

/// Vòng nhận kết nối: HTTP thường hoặc TLS tuỳ byte đầu. Dừng khi `shutdown` xong.
pub(crate) async fn serve_dual<F>(listener: TcpListener, app: Router, acceptor: TlsAcceptor, shutdown: F) -> Result<(), String>
where F: Future<Output = ()> + Send + 'static {
    serve_limited(listener, app, Some(acceptor), shutdown, MAX_CONNECTIONS, HEADER_READ_TIMEOUT, SHUTDOWN_GRACE).await
}

/// Chỉ HTTP (khi HTTPS tắt hoặc không dựng được chứng chỉ): cùng vòng nhận, cùng trần kết nối và hạn đọc header như `serve_dual`.
pub(crate) async fn serve_plain<F>(listener: TcpListener, app: Router, shutdown: F) -> Result<(), String>
where F: Future<Output = ()> + Send + 'static {
    serve_limited(listener, app, None, shutdown, MAX_CONNECTIONS, HEADER_READ_TIMEOUT, SHUTDOWN_GRACE).await
}

#[cfg(test)]
async fn serve_dual_limited<F>(listener: TcpListener, app: Router, acceptor: TlsAcceptor, shutdown: F, max_connections: usize) -> Result<(), String>
where F: Future<Output = ()> + Send + 'static {
    serve_limited(listener, app, Some(acceptor), shutdown, max_connections, HEADER_READ_TIMEOUT, SHUTDOWN_GRACE).await
}

/// Chạy một kết nối tới khi xong; nhận lệnh dừng thì báo hyper đóng êm (xong yêu cầu đang chạy, không nhận yêu cầu mới) rồi chờ nó xong.
macro_rules! drive {
    ($conn:expr, $stop:expr) => {{
        let conn = $conn;
        tokio::pin!(conn);
        tokio::select! {
            _ = conn.as_mut() => {}
            // `Ref` của watch không Send: bỏ ngay trong khối async, không giữ qua điểm await phía dưới.
            _ = async { let _ = $stop.wait_for(|stopping| *stopping).await; } => {
                conn.as_mut().graceful_shutdown();
                let _ = conn.as_mut().await;
            }
        }
    }};
}

async fn serve_limited<F>(listener: TcpListener, app: Router, acceptor: Option<TlsAcceptor>, shutdown: F, max_connections: usize,
    header_timeout: Duration, grace: Duration) -> Result<(), String>
where F: Future<Output = ()> + Send + 'static {
    let slots = Arc::new(tokio::sync::Semaphore::new(max_connections));
    // Chuyển hướng sang HTTPS chỉ có nghĩa khi đang phục vụ HTTPS.
    let redirect = acceptor.is_some() && redirect_enabled(true, &std::env::var("ZALO_PC_HTTPS_REDIRECT").unwrap_or_default());
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    tokio::pin!(shutdown);
    loop {
        let (stream, peer) = tokio::select! {
            _ = &mut shutdown => break,
            accepted = listener.accept() => match accepted { Ok(v) => v, Err(e) => { eprintln!("zalo-rs: accept lỗi: {e}"); continue; } },
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else { drop(stream); continue; };
        // Tắt Nagle: phản hồi nhỏ (API, 304) không phải chờ ACK trễ ~40 ms của phía khách.
        let _ = stream.set_nodelay(true);
        let app = app.clone();
        let acceptor = acceptor.clone();
        let mut stop = stop_rx.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let mut first = [0u8; 1];
            match tokio::time::timeout(Duration::from_secs(10), stream.peek(&mut first)).await {
                Ok(Ok(1)) => {}
                _ => return,
            }
            let mut builder = Builder::new(TokioExecutor::new());
            // Hẹn giờ phải đặt TRƯỚC header_read_timeout (hyper panic nếu có hạn mà không có timer).
            builder.http1().timer(TokioTimer::new()).header_read_timeout(header_timeout);
            let tls_acceptor = acceptor.filter(|_| first[0] == TLS_HELLO);
            let service = TowerToHyperService::new(connection_app(app, peer, tls_acceptor.is_some(), redirect));
            if let Some(acceptor) = tls_acceptor {
                if let Ok(Ok(tls)) = tokio::time::timeout(Duration::from_secs(10), acceptor.accept(stream)).await {
                    drive!(builder.serve_connection_with_upgrades(TokioIo::new(tls), service), stop);
                }
            } else {
                drive!(builder.serve_connection_with_upgrades(TokioIo::new(stream), service), stop);
            }
        });
    }
    // Dừng êm: không nhận thêm, báo mọi kết nối đóng êm, chờ tối đa `grace` cho tới khi trả đủ chỗ.
    let _ = stop_tx.send(true);
    let _ = tokio::time::timeout(grace, slots.acquire_many(max_connections as u32)).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::{HeaderValue, StatusCode}, response::Response};
    use tower::ServiceExt;

    fn browser_request(method: &str, path: &str, headers: &[(&str, &str)]) -> Request {
        let mut request = Request::builder().method(method).uri(path)
            .header(header::HOST, "ralo.lan:8095")
            .header(header::ACCEPT, "text/html,application/xhtml+xml,*/*;q=0.8")
            .body(Body::empty()).unwrap();
        for (name, value) in headers {
            request.headers_mut().insert(axum::http::HeaderName::from_bytes(name.as_bytes()).unwrap(), value.parse().unwrap());
        }
        request
    }

    async fn reply(peer: &str, tls: bool, redirect: bool, request: Request) -> Response {
        let app = Router::new().fallback(|| async { "unchanged" });
        connection_app(app, peer.parse().unwrap(), tls, redirect).oneshot(request).await.unwrap()
    }

    #[tokio::test]
    async fn http_browser_navigation_redirects_to_https_with_same_authority_path_and_query() {
        for host in ["ralo.lan:8095", "192.168.1.20:8095", "[fd00::20]:8095"] {
            for path in ["/", "/login?next=%2Fclassic&name=a%20b", "/classic?x=1&x=2"] {
                for dest in ["document", "iframe", "frame"] {
                    let request = browser_request("GET", path, &[("host", host), ("sec-fetch-mode", "navigate"), ("sec-fetch-dest", dest)]);
                    let response = reply("192.168.1.10:40000", false, true, request).await;
                    assert_eq!(response.status(), StatusCode::PERMANENT_REDIRECT);
                    assert_eq!(response.headers()[header::LOCATION], format!("https://{host}{path}"));
                    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
                }
            }
        }
    }

    #[tokio::test]
    async fn api_webhooks_streams_and_non_navigation_stay_on_http() {
        let mut requests = Vec::new();
        for path in ["/api", "/api/status", "/api/file/view?id=123", "/api/file/download?id=123", "/api/events", "/api/webhooks", "/webhook", "/webhook/in", "/webhooks", "/webhooks/in"] {
            requests.push(browser_request("GET", path, &[]));
        }
        for method in ["POST", "HEAD", "OPTIONS", "PUT", "DELETE"] {
            requests.push(browser_request(method, "/", &[]));
        }
        for headers in [
            vec![("accept", "application/json")], vec![("accept", "*/*")],
            vec![("accept", "text/event-stream")], vec![("accept", "text/html,text/event-stream")],
            vec![("upgrade", "websocket"), ("connection", "Upgrade")],
            vec![("sec-websocket-key", "fake-key")],
            vec![("sec-fetch-mode", "cors")], vec![("sec-fetch-mode", "same-origin")],
            vec![("sec-fetch-dest", "empty")], vec![("sec-fetch-dest", "script")],
            vec![("x-requested-with", "XMLHttpRequest")],
            vec![("x-ingress-path", "/api/hassio_ingress/fake-token")], vec![("X-Ingress-Path", "")],
            vec![("x-forwarded-proto", "https")], vec![("x-forwarded-for", "203.0.113.5")], vec![("x-forwarded-host", "ralo.example.com")],
            vec![("forwarded", "for=203.0.113.5;proto=https")], vec![("cf-visitor", "{\"scheme\":\"https\"}")],
        ] {
            requests.push(browser_request("GET", "/", &headers));
        }
        let mut no_accept = browser_request("GET", "/", &[]);
        no_accept.headers_mut().remove(header::ACCEPT);
        requests.push(no_accept);
        for request in requests {
            let case = format!("{} {} {:?}", request.method(), request.uri(), request.headers());
            let response = reply("192.168.1.10:40000", false, true, request).await;
            assert_eq!(response.status(), StatusCode::OK, "{case}");
            assert!(!response.headers().contains_key(header::LOCATION), "{case}");
        }
    }

    #[tokio::test]
    async fn loopback_including_macos_and_ipv4_mapped_loopback_is_not_redirected() {
        for peer in ["127.0.0.1:40000", "127.0.0.2:40000", "[::1]:40000", "[::ffff:127.0.0.1]:40000"] {
            let response = reply(peer, false, true, browser_request("GET", "/login", &[])).await;
            assert_eq!(response.status(), StatusCode::OK, "{peer}");
        }
    }

    #[tokio::test]
    async fn redirect_opt_out_https_disabled_and_https_requests_are_not_redirected() {
        for value in ["", "1", "true", "0", "false", " no ", "OFF"] {
            for https in [false, true] {
                let redirect = redirect_enabled(https, value);
                assert_eq!(redirect, https && matches!(value, "" | "1" | "true"));
                let response = reply("192.168.1.10:40000", false, redirect, browser_request("GET", "/", &[])).await;
                assert_eq!(response.status(), if redirect { StatusCode::PERMANENT_REDIRECT } else { StatusCode::OK });
            }
        }
        let response = reply("192.168.1.10:40000", true, true, browser_request("GET", "/", &[])).await;
        assert_eq!(response.status(), StatusCode::OK);
        // Nhánh HTTPS tắt (hoặc tạo chứng chỉ thất bại) dùng router gốc, không gắn chính sách TLS.
        let app = Router::new().fallback(|| async { "http only" });
        assert_eq!(app.oneshot(browser_request("GET", "/", &[])).await.unwrap().status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn forwarded_headers_never_steer_redirect_and_invalid_authority_is_rejected() {
        // Qua reverse proxy (có X-Forwarded-*): KHÔNG chuyển hướng (M1, tránh vòng lặp) — và tuyệt đối không dùng X-Forwarded-Host làm đích.
        let response = reply("192.168.1.10:40000", false, true, browser_request("GET", "/", &[
            ("x-forwarded-host", "other.invalid"), ("x-forwarded-proto", "https"), ("x-forwarded-for", "127.0.0.1"),
        ])).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(!response.headers().contains_key(header::LOCATION));
        for host in ["", "user@ralo.lan:8095", "ralo.lan/path", "ralo.lan:99999", "ralo.lan:abc", "ralo.lan:", "[fd00::20]:99999"] {
            let response = reply("192.168.1.10:40000", false, true, browser_request("GET", "/", &[("host", host)])).await;
            assert_eq!(response.status(), StatusCode::OK, "{host}");
        }
        let mut request = browser_request("GET", "/", &[]);
        request.headers_mut().remove(header::HOST);
        assert_eq!(reply("192.168.1.10:40000", false, true, request).await.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn only_tls_session_cookies_gain_secure_without_losing_other_cookie_headers() {
        for tls in [false, true] {
            let app = Router::new().fallback(|| async {
                let mut response = ().into_response();
                for cookie in ["zalo_pc_app=session; HttpOnly; Path=/; SameSite=Lax", "other=keep; Path=/", "zalo_pc_app=; Max-Age=0; Secure"] {
                    response.headers_mut().append(header::SET_COOKIE, cookie.parse().unwrap());
                }
                response
            });
            let response = connection_app(app, "192.168.1.10:40000".parse().unwrap(), tls, false)
                .oneshot(browser_request("POST", "/api/app/login", &[])).await.unwrap();
            let cookies: Vec<_> = response.headers().get_all(header::SET_COOKIE).iter().collect();
            assert_eq!(cookies.len(), 3);
            assert_eq!(cookies[0].to_str().unwrap().ends_with("; Secure"), tls);
            assert_eq!(cookies[1], &HeaderValue::from_static("other=keep; Path=/"));
            assert_eq!(cookies[2], &HeaderValue::from_static("zalo_pc_app=; Max-Age=0; Secure"));
        }
    }

    #[tokio::test]
    async fn https_login_sets_secure_cookie_and_keeps_session_working() {
        let root = crate::test_support::Fixture::new();
        let app = crate::rest::router(root.config(&[]).unwrap());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let acceptor = acceptor(&root.0.join("tls"), addr).unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(serve_dual(listener, app, acceptor, async move { let _ = stopped.await; }));
        let client = reqwest::Client::builder().no_proxy().danger_accept_invalid_certs(true)
            .redirect(reqwest::redirect::Policy::none()).build().unwrap();
        for scheme in ["http", "https"] {
            let base = format!("{scheme}://{addr}");
            assert_eq!(client.get(format!("{base}/login")).header(header::ACCEPT, "text/html").send().await.unwrap().status(), StatusCode::OK);
            let login = client.post(format!("{base}/api/app/login")).header(header::CONTENT_TYPE, "application/json")
                .body(r#"{"username":"nguoi-thu","password":"mat-khau-gia-de-thu"}"#).send().await.unwrap();
            assert_eq!(login.status(), StatusCode::OK);
            let cookie = login.headers()[header::SET_COOKIE].to_str().unwrap();
            assert_eq!(cookie.contains("; Secure"), scheme == "https");
            let cookie = cookie.split(';').next().unwrap();
            let status = client.get(format!("{base}/api/app/status")).header(header::COOKIE, cookie)
                .send().await.unwrap().text().await.unwrap();
            let status: serde_json::Value = serde_json::from_str(&status).unwrap();
            assert_eq!(status["logged_in"], true);
            let logout = client.post(format!("{base}/api/app/logout")).header(header::COOKIE, cookie).send().await.unwrap();
            assert_eq!(logout.status(), StatusCode::OK);
            assert_eq!(logout.headers()[header::SET_COOKIE].to_str().unwrap().contains("; Secure"), scheme == "https");
        }
        let _ = stop.send(());
        server.await.unwrap().unwrap();
    }

    /// HTTP thường và HTTPS (chứng chỉ tự ký) trả lời trên CÙNG một cổng; chứng chỉ được lưu và dùng lại ở lần sau.
    #[tokio::test]
    async fn http_and_https_share_one_port_and_the_certificate_is_reused() {
        let root = crate::test_support::Fixture::new();
        let dir = root.0.join("tls");
        let app = Router::new().route("/ping", axum::routing::get(|| async { "pong" }));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let acceptor = acceptor(&dir, addr).unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(serve_dual(listener, app, acceptor, async move { let _ = stopped.await; }));
        let client = reqwest::Client::builder().no_proxy().danger_accept_invalid_certs(true).build().unwrap();
        for scheme in ["http", "https"] {
            let body = client.get(format!("{scheme}://{addr}/ping")).send().await.unwrap().text().await.unwrap();
            assert_eq!(body, "pong", "{scheme}");
        }
        let first = std::fs::read(dir.join("cert.der")).unwrap();
        assert!(acceptor_ok(&dir, addr) && std::fs::read(dir.join("cert.der")).unwrap() == first, "chứng chỉ phải được dùng lại");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(dir.join("key.der")).unwrap().permissions().mode() & 0o777, 0o600, "khoá riêng quyền 0600");
        let _ = stop.send(());
        server.await.unwrap().unwrap();
    }

    /// Quá trần kết nối thì kết nối mới bị đóng ngay (không tạo task); khi kết nối cũ đóng, slot được trả và phục vụ lại bình thường.
    #[tokio::test]
    async fn connection_cap_sheds_excess_and_recovers_after_close() {
        use tokio::io::AsyncReadExt;
        let root = crate::test_support::Fixture::new();
        let dir = root.0.join("tls");
        let app = Router::new().route("/ping", axum::routing::get(|| async { "pong" }));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let acceptor = acceptor(&dir, addr).unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(serve_dual_limited(listener, app, acceptor, async move { let _ = stopped.await; }, 2));
        let first = tokio::net::TcpStream::connect(addr).await.unwrap();
        let second = tokio::net::TcpStream::connect(addr).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let mut third = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut byte = [0u8; 1];
        let read = tokio::time::timeout(std::time::Duration::from_secs(3), third.read(&mut byte)).await.expect("kết nối vượt trần phải bị đóng ngay");
        assert!(matches!(read, Ok(0) | Err(_)), "kết nối vượt trần không được phục vụ");
        drop(first);
        drop(second);
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let mut body = String::new();
        for _ in 0..40 {
            if let Ok(response) = client.get(format!("http://{addr}/ping")).send().await {
                if let Ok(text) = response.text().await { body = text; break; }
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        assert_eq!(body, "pong", "slot phải được trả lại sau khi kết nối cũ đóng");
        let _ = stop.send(());
        server.await.unwrap().unwrap();
    }

    /// Một kết nối gửi dở header rồi im lặng (slowloris) không được giữ chỗ vô hạn: máy chủ phải tự đóng sau hạn đọc header.
    #[tokio::test]
    async fn a_connection_that_stalls_mid_header_is_closed_by_the_server() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let root = crate::test_support::Fixture::new();
        let app = Router::new().route("/ping", axum::routing::get(|| async { "pong" }));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let acceptor = acceptor(&root.0.join("tls"), addr).unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(serve_dual(listener, app, acceptor, async move { let _ = stopped.await; }));
        let mut stalled = tokio::net::TcpStream::connect(addr).await.unwrap();
        stalled.write_all(b"GET /ping HTTP/1.1\r\nHost: x\r\nX-Dang-Do: ").await.unwrap();
        let mut buf = [0u8; 256];
        let closed = tokio::time::timeout(std::time::Duration::from_secs(40), stalled.read(&mut buf)).await;
        assert!(closed.is_ok(), "kết nối gửi dở header rồi im lặng vẫn còn mở sau 40 giây");
        // Máy chủ vẫn phục vụ bình thường.
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        assert_eq!(client.get(format!("http://{addr}/ping")).send().await.unwrap().text().await.unwrap(), "pong");
        let _ = stop.send(());
        server.await.unwrap().unwrap();
    }

    async fn spawn_plain(app: Router, max: usize, header: Duration, grace: Duration) -> (SocketAddr, tokio::sync::oneshot::Sender<()>, tokio::task::JoinHandle<Result<(), String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(serve_limited(listener, app, None, async move { let _ = stopped.await; }, max, header, grace));
        (addr, stop, server)
    }

    /// Hạn đọc header chỉ áp lúc ĐỢI header: slowloris bị đóng nhanh, còn phản hồi phát luồng dài hơn hạn vẫn tới đủ.
    #[tokio::test]
    async fn header_timeout_closes_stalled_requests_but_not_long_streams_or_websockets() {
        use axum::{body::Body, extract::ws::{Message as AxumMessage, WebSocketUpgrade}, routing::get};
        use futures_util::{SinkExt, StreamExt};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let app = Router::new()
            .route("/ping", get(|| async { "pong" }))
            .route("/stream", get(|| async {
                let chunks = futures_util::stream::unfold(0u8, |i| async move {
                    if i == 6 { return None; }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    Some((Ok::<_, std::io::Error>(axum::body::Bytes::from_static(b"chunk;")), i + 1))
                });
                Body::from_stream(chunks)
            }))
            .route("/ws", get(|ws: WebSocketUpgrade| async move {
                ws.on_upgrade(|mut socket| async move {
                    while let Some(Ok(message)) = socket.recv().await {
                        if let AxumMessage::Text(text) = message { if socket.send(AxumMessage::Text(text)).await.is_err() { break; } }
                    }
                })
            }));
        let (addr, stop, server) = spawn_plain(app, 100, Duration::from_secs(1), Duration::from_secs(5)).await;
        // WebSocket mở trước, nằm im lâu hơn hạn header (1 giây) mà vẫn sống.
        let (mut socket, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws")).await.unwrap();
        // Slowloris: gửi dở header rồi im.
        let mut stalled = tokio::net::TcpStream::connect(addr).await.unwrap();
        stalled.write_all(b"GET /ping HTTP/1.1\r\nHost: x\r\nX-Dang-Do: ").await.unwrap();
        let mut buf = [0u8; 256];
        let closed = tokio::time::timeout(Duration::from_secs(6), stalled.read(&mut buf)).await;
        assert!(closed.is_ok(), "header gửi dở phải bị đóng sau hạn đọc header (1 giây trong test này)");
        // Phản hồi phát luồng 3 giây (> hạn 1 giây) vẫn tới đủ.
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let body = client.get(format!("http://{addr}/stream")).send().await.unwrap().text().await.unwrap();
        assert_eq!(body, "chunk;".repeat(6));
        // WebSocket vẫn sống sau khi đã im > 3 giây.
        socket.send(tokio_tungstenite::tungstenite::Message::Text("xin chao".into())).await.unwrap();
        let echoed = tokio::time::timeout(Duration::from_secs(3), socket.next()).await.expect("WS phải còn sống").unwrap().unwrap();
        assert_eq!(echoed.into_text().unwrap(), "xin chao");
        assert_eq!(client.get(format!("http://{addr}/ping")).send().await.unwrap().text().await.unwrap(), "pong");
        let _ = stop.send(());
        tokio::time::timeout(Duration::from_secs(10), server).await.expect("dừng êm trong hạn").unwrap().unwrap();
    }

    /// Nhánh chỉ-HTTP (HTTPS tắt) cũng có trần kết nối như nhánh kép.
    #[tokio::test]
    async fn plain_http_branch_has_the_connection_cap() {
        use tokio::io::AsyncReadExt;
        let app = Router::new().route("/ping", axum::routing::get(|| async { "pong" }));
        let (addr, stop, server) = spawn_plain(app, 2, Duration::from_secs(20), Duration::from_secs(5)).await;
        let first = tokio::net::TcpStream::connect(addr).await.unwrap();
        let second = tokio::net::TcpStream::connect(addr).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        let mut third = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut byte = [0u8; 1];
        let read = tokio::time::timeout(Duration::from_secs(3), third.read(&mut byte)).await.expect("kết nối vượt trần phải bị đóng ngay");
        assert!(matches!(read, Ok(0) | Err(_)));
        drop((first, second));
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let mut body = String::new();
        for _ in 0..40 {
            if let Ok(response) = client.get(format!("http://{addr}/ping")).send().await { if let Ok(text) = response.text().await { body = text; break; } }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(body, "pong");
        let _ = stop.send(());
        tokio::time::timeout(Duration::from_secs(10), server).await.unwrap().unwrap().unwrap();
    }

    /// Lệnh dừng: yêu cầu đang xử lý được chạy nốt (không bị cắt), kết nối mới không còn được nhận, và hàm trả về trong hạn chờ.
    #[tokio::test]
    async fn shutdown_lets_in_flight_requests_finish_and_then_returns() {
        let app = Router::new().route("/slow", axum::routing::get(|| async { tokio::time::sleep(Duration::from_millis(1500)).await; "xong" }));
        let (addr, stop, server) = spawn_plain(app, 100, Duration::from_secs(20), Duration::from_secs(5)).await;
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let request = tokio::spawn({ let client = client.clone(); async move { client.get(format!("http://{addr}/slow")).send().await.unwrap().text().await.unwrap() } });
        tokio::time::sleep(Duration::from_millis(300)).await;
        let began = std::time::Instant::now();
        let _ = stop.send(());
        assert_eq!(tokio::time::timeout(Duration::from_secs(5), request).await.unwrap().unwrap(), "xong", "yêu cầu đang chạy không được bị cắt khi dừng");
        tokio::time::timeout(Duration::from_secs(8), server).await.expect("máy chủ phải thoát trong hạn chờ").unwrap().unwrap();
        assert!(began.elapsed() < Duration::from_secs(5), "thoát ngay khi kết nối cuối xong, không chờ hết hạn");
    }

    fn acceptor_ok(dir: &Path, addr: SocketAddr) -> bool { acceptor(dir, addr).is_ok() }
}
