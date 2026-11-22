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
    asset!("/ui/app.css", "zalo/app.css", "text/css", Public),
    asset!("/ui/sse.js", "zalo/sse.js", "text/javascript", Script),
    asset!("/ui/app.js", "zalo/app.js", "text/javascript", Script),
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
}

pub(super) fn redirect(location: &'static str) -> Response {
    (StatusCode::FOUND, [(header::LOCATION, location), (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer")]).into_response()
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
        return error(StatusCode::NOT_FOUND, "not_found");
    };
    if access != Access::Public {
        let logged_in = authenticated(&app, &headers);
        match access {
            Access::Login if logged_in => return redirect("/"),
            Access::Page if !logged_in => return redirect("/login"),
            Access::Script if !logged_in => return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"),
            _ => {}
        }
    }
    let mime = if mime == "text/html" { "text/html; charset=utf-8" } else { mime };
    let mut response = ([(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, "no-cache"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"), (header::REFERRER_POLICY, "no-referrer"),
        (header::X_FRAME_OPTIONS, "SAMEORIGIN")], data).into_response();
    if mime.starts_with("text/html") {
        // Hash của script inline duy nhất, trong static/login.html.
        response.headers_mut().insert(header::CONTENT_SECURITY_POLICY, concat!(
            "default-src 'self'; base-uri 'self'; object-src 'none'; frame-ancestors 'self'; ",
            "script-src 'self' 'sha256-jdkLzze7t0Wpn9k4kvVeFZLxiKbrKUZ1vqniZqe7UBM='; ",
            "style-src 'self' 'unsafe-inline'; img-src 'self' https: data: blob:; media-src 'self' https: blob:"
        ).parse().unwrap());
    }
    response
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
}
