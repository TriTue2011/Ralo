use super::*;
use axum::http::Uri;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Access { Page, Login, Script, Public }

struct Asset(&'static str, &'static str, Access, &'static [u8]);

macro_rules! asset {
    ($path:literal, $file:literal, $mime:literal, $access:ident) => {
        Asset($path, $mime, Access::$access, include_bytes!(concat!("../../static/", $file)))
    };
}
macro_rules! font {
    ($file:literal) => {
        Asset(concat!("/fonts/", $file), "font/woff2", Access::Public,
            include_bytes!(concat!("../../static/fonts/", $file)))
    };
}

const ASSETS: &[Asset] = &[
    asset!("/", "zalo/index.html", "text/html", Page),
    asset!("/login", "login.html", "text/html", Login),
    asset!("/classic", "app.html", "text/html", Page),
    asset!("/call", "zalo/call.html", "text/html", Page),
    asset!("/ui/call.css", "zalo/call.css", "text/css", Public),
    asset!("/ui/call.js", "zalo/call.js", "text/javascript", Script),
    asset!("/call-video", "zalo/call-video.html", "text/html", Page),
    asset!("/ui/call-video.css", "zalo/call-video.css", "text/css", Public),
    asset!("/ui/call-video.js", "zalo/call-video.js", "text/javascript", Script),
    asset!("/ui/video-ws.js", "zalo/video-ws.js", "text/javascript", Script),
    asset!("/ui/mic-worklet.js", "zalo/mic-worklet.js", "text/javascript", Script),
    asset!("/ui/app.css", "zalo/app.css", "text/css", Public),
    asset!("/ui/errors.js", "zalo/errors.js", "text/javascript", Script),
    asset!("/ui/sse.js", "zalo/sse.js", "text/javascript", Script),
    asset!("/ui/lowlat.js", "zalo/lowlat.js", "text/javascript", Script),
    asset!("/ui/look.js", "zalo/look.js", "text/javascript", Script),
    asset!("/ui/emoji-data.js", "zalo/emoji-data.js", "text/javascript", Script),
    asset!("/ui/emoji.js", "zalo/emoji.js", "text/javascript", Script),
    asset!("/ui/wallpaper-art.js", "zalo/wallpaper-art.js", "text/javascript", Script),
    asset!("/ui/wallpaper.js", "zalo/wallpaper.js", "text/javascript", Script),
    asset!("/ui/ai-autoreply.js", "zalo/ai-autoreply.js", "text/javascript", Script),
    asset!("/ui/ai-settings.js", "zalo/ai-settings.js", "text/javascript", Script),
    asset!("/ui/ai-chat.js", "zalo/ai-chat.js", "text/javascript", Script),
    asset!("/ui/timeline.js", "zalo/timeline.js", "text/javascript", Script),
    asset!("/ui/app.js", "zalo/app.js", "text/javascript", Script),
    asset!("/ui/img/ralo-512.png", "zalo/img/ralo-512.png", "image/png", Public),
    asset!("/ui/img/ralo-192.png", "zalo/img/ralo-192.png", "image/png", Public),
    asset!("/ui/img/ralo-64.png", "zalo/img/ralo-64.png", "image/png", Public),
    asset!("/app.js", "app.js", "text/javascript", Script),
    asset!("/style.css", "style.css", "text/css", Public),
    font!("ibmplexmono-400-latin.woff2"),
    font!("ibmplexmono-400-vietnamese.woff2"),
    font!("ibmplexmono-500-latin.woff2"),
    font!("ibmplexmono-500-vietnamese.woff2"),
    font!("ibmplexsans-400-latin.woff2"),
    font!("ibmplexsans-400-vietnamese.woff2"),
    font!("ibmplexsans-500-latin.woff2"),
    font!("ibmplexsans-500-vietnamese.woff2"),
    font!("ibmplexsans-600-latin.woff2"),
    font!("ibmplexsans-600-vietnamese.woff2"),
];

pub(super) fn routes() -> Router<Arc<App>> {
    ASSETS.iter().fold(Router::new(), |router, asset| router.route(asset.0, get(serve)))
        .route("/ui/{*path}", get(serve))
        .route("/fonts/{*path}", get(serve))
        .route("/favicon.ico", get(favicon))
}

// Phục vụ /favicon.ico: PNG icon Ralo 64×64 —
// trình duyệt gọi /favicon.ico ngay khi mở tab, không có hàm này thì 404 mỗi lần tải trang.
async fn favicon() -> Response {
    const PNG: &[u8] = include_bytes!("../../static/zalo/img/ralo-64.png");
    ([(header::CONTENT_TYPE, "image/png"),
      (header::CACHE_CONTROL, "public, max-age=86400"),
      (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
      (header::REFERRER_POLICY, "no-referrer")],
     axum::body::Body::from(PNG)).into_response()
}

pub(super) fn redirect_for(app: &App, location: &str) -> Response {
    let target = match app.ingress_prefix.as_deref() {
        Some(prefix) if location.starts_with('/') && !location.starts_with("//") => format!("{prefix}{location}"),
        _ => location.to_owned(),
    };
    let value = axum::http::HeaderValue::from_str(&target).unwrap_or_else(|_| axum::http::HeaderValue::from_static("/"));
    (StatusCode::FOUND, [
        (header::LOCATION, value),
        (header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store")),
        (header::REFERRER_POLICY, axum::http::HeaderValue::from_static("no-referrer")),
    ]).into_response()
}

async fn serve(State(app): State<Arc<App>>, uri: Uri, headers: HeaderMap) -> Response {
    let path = uri.path();
    if !app.config.ui {
        return if path == "/" {
            Json(json!({"ui":false,"message":"Ban nay khong co giao dien web: cau hinh bang bien moi truong .env / tuy chon add-on, hoac dich vu Home Assistant zalo_call.get_app_settings / set_app_settings, hoac curl toi /api/...","status":"/api/app/status"})).into_response()
        } else {
            (StatusCode::NOT_FOUND, Json(json!({"error":"khong_co_giao_dien","ui":false}))).into_response()
        };
    }
    let Some(&Asset(_, mime, access, data)) = ASSETS.iter().find(|asset| asset.0 == path) else {
        if let Some((mime, data)) = super::zalo_pc_assets::lookup(path) {
            let mut response = (
                [
                    (header::CONTENT_TYPE, mime),
                    (header::CACHE_CONTROL, "public, max-age=86400"),
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                    (header::REFERRER_POLICY, "no-referrer"),
                ],
                axum::body::Body::from(data),
            )
                .into_response();
            if app.ingress_prefix.is_none() {
                response
                    .headers_mut()
                    .insert(header::X_FRAME_OPTIONS, "SAMEORIGIN".parse().unwrap());
            }
            return response;
        }
        return error(StatusCode::NOT_FOUND, "not_found");
    };
    if access != Access::Public {
        let mut query_token = "";
        if app.config.personal_mode {
            if let Some(q) = uri.query() {
                for pair in q.split('&') {
                    if let Some((k, v)) = pair.split_once('=') {
                        if (k == "token" || k == "t") && !v.is_empty() {
                            let auth = app.auth.lock().unwrap();
                            if auth.validate(v, &app.config.username, auth::now()) {
                                query_token = v;
                                break;
                            }
                        }
                    }
                }
            }
        }
        let logged_in = !query_token.is_empty() || authenticated(&app, &headers);
        match access {
            Access::Login if logged_in || app.config.personal_mode => return redirect_for(&app, "/"),
            Access::Page if !logged_in => return redirect_for(&app, "/login"),
            Access::Script if !logged_in => return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"),
            _ => {}
        }
    }
    let mime_ct = if mime == "text/html" { "text/html; charset=utf-8" } else { mime };
    let ready = prepared(path, mime, data, app.ingress_prefix.as_deref());
    let etag = axum::http::HeaderValue::from_str(&ready.etag).unwrap();
    // Trang HTML có thể kèm Set-Cookie (?token=) và CSP riêng nên luôn trả đủ; tệp tĩnh thì
    // trả 304 khi trình duyệt còn đúng bản — mở lại app không phải tải lại ~2,6 MB mỗi lần.
    if mime != "text/html" && if_none_match(&headers, &ready.etag) {
        return (StatusCode::NOT_MODIFIED, [(header::ETAG, etag),
            (header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-cache")),
            (header::VARY, axum::http::HeaderValue::from_static("Accept-Encoding"))]).into_response();
    }
    let gzip = ready.gzip.as_ref().filter(|_| accepts_gzip(&headers));
    let body = match gzip {
        Some(z) => axum::body::Body::from(z.clone()),
        None => axum::body::Body::from(ready.plain.clone()),
    };
    let mut response = ([(header::CONTENT_TYPE, mime_ct), (header::CACHE_CONTROL, "no-cache"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"), (header::REFERRER_POLICY, "no-referrer")], body).into_response();
    response.headers_mut().insert(header::VARY, axum::http::HeaderValue::from_static("Accept-Encoding"));
    if mime != "text/html" {
        response.headers_mut().insert(header::ETAG, etag);
    }
    if gzip.is_some() {
        response.headers_mut().insert(header::CONTENT_ENCODING, axum::http::HeaderValue::from_static("gzip"));
    }
    if app.config.personal_mode {
        if let Some(q) = uri.query() {
            for pair in q.split('&') {
                if let Some((k, v)) = pair.split_once('=') {
                    if (k == "token" || k == "t") && !v.is_empty() {
                        let auth = app.auth.lock().unwrap();
                        if auth.validate(v, &app.config.username, auth::now()) {
                            if let Ok(val) = cookie(&app, v, app.config.session_seconds as u64).parse() {
                                response.headers_mut().insert(header::SET_COOKIE, val);
                            }
                            break;
                        }
                    }
                }
            }
        }
    }
    if app.ingress_prefix.is_none() {
        response.headers_mut().insert(header::X_FRAME_OPTIONS, "SAMEORIGIN".parse().unwrap());
    }
    if mime == "text/html" {
        let extra = app.ingress_prefix.as_deref()
            .map(|p| crate::ha_ingress::shim_csp_hash(p))
            .filter(|h| !h.is_empty())
            .map(|h| format!(" 'sha256-{h}'"))
            .unwrap_or_default();
        // Hash của script inline duy nhất trong static/login.html (+ hash shim khi qua HA Ingress).
        let csp = format!(
            "default-src 'self'; base-uri 'self'; object-src 'none'; frame-ancestors 'self'; \
             script-src 'self' 'sha256-jdkLzze7t0Wpn9k4kvVeFZLxiKbrKUZ1vqniZqe7UBM='{extra}; \
             style-src 'self' 'unsafe-inline'; img-src 'self' https: data: blob:; media-src 'self' https: blob:"
        );
        response.headers_mut().insert(header::CONTENT_SECURITY_POLICY, csp.parse().unwrap());
    }
    response
}

/// Một tài nguyên đã chuẩn bị sẵn cho tiến trình này: thân (sau khi viết lại theo HA Ingress),
/// bản gzip (chỉ kiểu chữ) và ETag tính từ nội dung. Tính một lần rồi giữ, vì tài nguyên nhúng
/// trong nhị phân và tiền tố Ingress không đổi khi đang chạy.
struct Prepared { plain: axum::body::Bytes, gzip: Option<axum::body::Bytes>, etag: String }

fn prepared(path: &str, mime: &str, data: &'static [u8], prefix: Option<&str>) -> Arc<Prepared> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<(String, Option<String>), Arc<Prepared>>>> = OnceLock::new();
    let key = (path.to_owned(), prefix.map(str::to_owned));
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(hit) = cache.lock().unwrap().get(&key) {
        return hit.clone();
    }
    let plain: axum::body::Bytes = match prefix {
        Some(p) if mime == "text/html" => crate::ha_ingress::rewrite_html(std::str::from_utf8(data).unwrap_or(""), p).into_bytes().into(),
        Some(p) if mime == "text/css" => crate::ha_ingress::rewrite_css(std::str::from_utf8(data).unwrap_or(""), p).into_bytes().into(),
        _ => axum::body::Bytes::from_static(data),
    };
    let textual = mime.starts_with("text/") || mime.ends_with("json") || mime.ends_with("+xml");
    let gzip = (textual && plain.len() > 1024).then(|| {
        use std::io::Write;
        let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        z.write_all(&plain).expect("gzip vào bộ nhớ");
        axum::body::Bytes::from(z.finish().expect("gzip vào bộ nhớ"))
    });
    use sha2::Digest;
    let digest = sha2::Sha256::digest(&plain);
    let etag = format!("\"{}\"", digest[..12].iter().map(|b| format!("{b:02x}")).collect::<String>());
    let ready = Arc::new(Prepared { plain, gzip, etag });
    cache.lock().unwrap().insert(key, ready.clone());
    ready
}

fn if_none_match(headers: &HeaderMap, etag: &str) -> bool {
    headers.get_all(header::IF_NONE_MATCH).iter().filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|t| t.trim().trim_start_matches("W/"))
        .any(|t| t == etag || t == "*")
}

fn accepts_gzip(headers: &HeaderMap) -> bool {
    headers.get_all(header::ACCEPT_ENCODING).iter().filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|e| {
            let mut parts = e.split(';');
            let name = parts.next().unwrap_or("").trim();
            let q_zero = parts.any(|p| matches!(p.trim().replace(' ', "").as_str(), "q=0" | "q=0.0" | "q=0.00" | "q=0.000"));
            (name.eq_ignore_ascii_case("gzip") || name == "*") && !q_zero
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use tower::ServiceExt;

    async fn fetch(app: &Router, path: &str, cookie: &str) -> Response {
        app.clone().oneshot(Request::builder().uri(path).header(header::COOKIE, cookie)
            .body(Body::empty()).unwrap()).await.unwrap()
    }

    #[tokio::test]
    async fn asset_table_respects_cookie_and_does_not_resolve_paths() {
        let root = crate::test_support::Fixture::new();
        let app = router(root.config(&[]).unwrap());
        let cookie = super::super::tests::login_ok(&app).await;
        for &Asset(path, mime, access, data) in ASSETS {
            let anonymous = fetch(&app, path, "").await;
            match access {
                Access::Page => {
                    assert_eq!(anonymous.status(), StatusCode::FOUND);
                    assert_eq!(anonymous.headers()[header::LOCATION], "/login");
                },
                Access::Script => assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED),
                _ => assert_eq!(anonymous.status(), StatusCode::OK),
            }
            let response = fetch(&app, path, if access == Access::Login { "" } else { &cookie }).await;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()[header::CONTENT_TYPE].to_str().unwrap().split(';').next(), Some(mime));
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-cache");
            assert_eq!(response.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
            assert_eq!(response.headers()[header::REFERRER_POLICY], "no-referrer");
            assert_eq!(to_bytes(response.into_body(), usize::MAX).await.unwrap().as_ref(), data);
        }
        assert_eq!(fetch(&app, "/login", &cookie).await.headers()[header::LOCATION], "/");
        for path in ["/ui/../app.js", "/ui/%2e%2e/app.js", "/fonts/%252e%252e/app.js", "/fonts/%2fetc/passwd", "/ui/session.json"] {
            assert_eq!(fetch(&app, path, &cookie).await.status(), StatusCode::NOT_FOUND);
        }
        let off = router(root.config(&[("ZALO_PC_UI", "off")]).unwrap());
        assert_eq!(fetch(&off, "/ui/app.js", "").await.status(), StatusCode::NOT_FOUND);
        assert_eq!(fetch(&off, "/", "").await.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn static_assets_gzip_and_revalidate_with_etag() {
        let root = crate::test_support::Fixture::new();
        let app = router(root.config(&[]).unwrap());
        let cookie = super::super::tests::login_ok(&app).await;
        let get = |extra: Vec<(header::HeaderName, String)>| {
            let mut req = Request::builder().uri("/ui/app.js").header(header::COOKIE, cookie.clone());
            for (k, v) in extra { req = req.header(k, v); }
            app.clone().oneshot(req.body(Body::empty()).unwrap())
        };
        let original = include_bytes!("../../static/zalo/app.js");
        // gzip khi được nhận, giải nén ra đúng bản gốc
        let zipped = get(vec![(header::ACCEPT_ENCODING, "br, gzip;q=0.8".into())]).await.unwrap();
        assert_eq!(zipped.headers()[header::CONTENT_ENCODING], "gzip");
        let etag = zipped.headers()[header::ETAG].to_str().unwrap().to_owned();
        let z = to_bytes(zipped.into_body(), usize::MAX).await.unwrap();
        assert!(z.len() < original.len() / 2, "gzip {} / {}", z.len(), original.len());
        let mut back = Vec::new();
        std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(z.as_ref()), &mut back).unwrap();
        assert_eq!(back.as_slice(), original.as_slice());
        // không nhận gzip (hoặc q=0) ⇒ bản thường, cùng ETag
        for ae in ["", "gzip;q=0", "identity"] {
            let plain = get(vec![(header::ACCEPT_ENCODING, ae.into())]).await.unwrap();
            assert!(plain.headers().get(header::CONTENT_ENCODING).is_none(), "{ae}");
            assert_eq!(plain.headers()[header::ETAG], etag.as_str());
        }
        // còn đúng bản ⇒ 304 không thân; sai bản ⇒ 200 đủ thân
        let hit = get(vec![(header::IF_NONE_MATCH, etag.clone())]).await.unwrap();
        assert_eq!(hit.status(), StatusCode::NOT_MODIFIED);
        assert!(to_bytes(hit.into_body(), usize::MAX).await.unwrap().is_empty());
        let weak = get(vec![(header::IF_NONE_MATCH, format!("\"x\", W/{etag}"))]).await.unwrap();
        assert_eq!(weak.status(), StatusCode::NOT_MODIFIED);
        let miss = get(vec![(header::IF_NONE_MATCH, "\"cu\"".into())]).await.unwrap();
        assert_eq!(miss.status(), StatusCode::OK);
        // 304 không được lách đăng nhập
        let anon = app.clone().oneshot(Request::builder().uri("/ui/app.js")
            .header(header::IF_NONE_MATCH, etag.clone()).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(anon.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn favicon_returns_png_without_login_and_when_pin_locked() {
        const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";
        let root = crate::test_support::Fixture::new();
        let app = router(root.config(&[]).unwrap());
        let resp = fetch(&app, "/favicon.ico", "").await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers()[header::CONTENT_TYPE], "image/png");
        assert_eq!(resp.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(resp.headers()[header::REFERRER_POLICY], "no-referrer");
        assert!(resp.headers()[header::CACHE_CONTROL].to_str().unwrap().contains("max-age"));
        let body = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        assert!(body.starts_with(PNG_MAGIC));
        assert_eq!(body.as_ref(), include_bytes!("../../static/zalo/img/ralo-64.png"));

        let locked_app = router(root.config(&[("ZALO_PC_APP_PIN", "fake-pin")]).unwrap());
        let cookie = super::super::tests::login_ok(&locked_app).await;
        let locked_resp = fetch(&locked_app, "/favicon.ico", &cookie).await;
        assert_eq!(locked_resp.status(), StatusCode::OK);
        assert_eq!(locked_resp.headers()[header::CONTENT_TYPE], "image/png");
        let locked_body = to_bytes(locked_resp.into_body(), usize::MAX).await.unwrap();
        assert!(locked_body.starts_with(PNG_MAGIC));
    }

    #[tokio::test]
    async fn ralo_icon_assets_return_png_without_login_and_when_pin_locked() {
        const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";
        let root = crate::test_support::Fixture::new();
        let app = router(root.config(&[]).unwrap());

        let resp = fetch(&app, "/ui/img/ralo-192.png", "").await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers()[header::CONTENT_TYPE], "image/png");
        assert_eq!(resp.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(resp.headers()[header::REFERRER_POLICY], "no-referrer");
        let body = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        assert!(body.starts_with(PNG_MAGIC));
        assert_eq!(body.as_ref(), include_bytes!("../../static/zalo/img/ralo-192.png"));

        for path in ["/ui/img/ralo-64.png", "/ui/img/ralo-512.png"] {
            let r = fetch(&app, path, "").await;
            assert_eq!(r.status(), StatusCode::OK);
            assert_eq!(r.headers()[header::CONTENT_TYPE], "image/png");
            let b = to_bytes(r.into_body(), usize::MAX).await.unwrap();
            assert!(b.starts_with(PNG_MAGIC));
        }

        let locked_app = router(root.config(&[("ZALO_PC_APP_PIN", "fake-pin")]).unwrap());
        let cookie = super::super::tests::login_ok(&locked_app).await;
        let locked_resp = fetch(&locked_app, "/ui/img/ralo-192.png", &cookie).await;
        assert_eq!(locked_resp.status(), StatusCode::OK);
        assert_eq!(locked_resp.headers()[header::CONTENT_TYPE], "image/png");
    }

    #[tokio::test]
    async fn zalo_pc_emoji_and_reaction_assets_are_sorted_and_public() {
        const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";
        let assets = crate::rest::zalo_pc_assets::ZALO_PC_ASSETS;
        assert!(assets.windows(2).all(|w| w[0].0 < w[1].0));

        let root = crate::test_support::Fixture::new();
        let app = router(root.config(&[]).unwrap());
        let cookie = super::super::tests::login_ok(&app).await;

        let svg_resp = fetch(&app, "/ui/zalo-pc/reactions/heart.svg", "").await;
        assert_eq!(svg_resp.status(), StatusCode::OK);
        assert_eq!(svg_resp.headers()[header::CONTENT_TYPE], "image/svg+xml");
        assert_eq!(svg_resp.headers()[header::CACHE_CONTROL], "public, max-age=86400");
        assert_eq!(svg_resp.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(svg_resp.headers()[header::REFERRER_POLICY], "no-referrer");
        assert_eq!(svg_resp.headers()[header::X_FRAME_OPTIONS], "SAMEORIGIN");
        let svg_body = to_bytes(svg_resp.into_body(), usize::MAX).await.unwrap();
        assert!(svg_body.starts_with(b"<svg"));

        let png_resp = fetch(&app, "/ui/zalo-pc/emoji-64/row-30-column-43.png", "").await;
        assert_eq!(png_resp.status(), StatusCode::OK);
        assert_eq!(png_resp.headers()[header::CONTENT_TYPE], "image/png");
        assert_eq!(png_resp.headers()[header::CACHE_CONTROL], "public, max-age=86400");
        let png_body = to_bytes(png_resp.into_body(), usize::MAX).await.unwrap();
        assert!(png_body.starts_with(PNG_MAGIC));

        let json_resp = fetch(&app, "/ui/zalo-pc/emoji-data.json", "").await;
        assert_eq!(json_resp.status(), StatusCode::OK);
        assert_eq!(json_resp.headers()[header::CONTENT_TYPE], "application/json");
        assert_eq!(json_resp.headers()[header::CACHE_CONTROL], "public, max-age=86400");

        assert_eq!(fetch(&app, "/ui/zalo-pc/../app.js", &cookie).await.status(), StatusCode::NOT_FOUND);

        let off = router(root.config(&[("ZALO_PC_UI", "off")]).unwrap());
        assert_eq!(fetch(&off, "/ui/zalo-pc/reactions/heart.svg", "").await.status(), StatusCode::NOT_FOUND);
        assert_eq!(fetch(&off, "/ui/zalo-pc/emoji-64/row-30-column-43.png", "").await.status(), StatusCode::NOT_FOUND);
        assert_eq!(fetch(&off, "/ui/zalo-pc/emoji-data.json", "").await.status(), StatusCode::NOT_FOUND);
    }
}
