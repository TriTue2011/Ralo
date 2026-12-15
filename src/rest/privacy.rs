use super::*;
use std::{collections::HashMap, net::IpAddr};

/// Trần số phiên đang mở khoá riêng tư; mục hết hạn bị dọn khi mở khoá mới, vượt trần thì bỏ mục sắp hết hạn nhất.
const MAX_UNLOCKED: usize = 64;

#[derive(Default)]
pub(super) struct Gate {
    unlocked: HashMap<String, f64>,
    limiter: Auth,
}

impl Gate {
    fn allowed(path: &str) -> bool {
        !path.contains("..") && !path.contains("//") && (matches!(path, "/" | "/login") ||
            ["/api/status", "/api/calls", "/api/app/", "/api/privacy/", "/ui/"].iter().any(|prefix| path.starts_with(prefix)))
    }

    fn is_unlocked(&mut self, token: &str, seconds: f64, at: f64) -> bool {
        let key = auth::digest(token);
        if self.unlocked.get(&key).is_some_and(|expiry| at <= *expiry) {
            self.unlocked.insert(key, at + seconds);
            true
        } else { self.unlocked.remove(&key); false }
    }

    fn status(&self, config: &Config, token: &str, at: f64) -> Value {
        if config.pin.is_none() { return json!({"enabled":false,"unlocked":true,"seconds_left":0}); }
        let left = self.unlocked.get(&auth::digest(token)).map_or(0, |expiry| (expiry - at).max(0.0) as u64);
        json!({"enabled":true,"unlocked":left > 0,"seconds_left":left})
    }

    fn unlock(&mut self, config: &Config, token: &str, pin: Option<&str>, ip: IpAddr, at: f64) -> Result<(), &'static str> {
        let Some(verifier) = &config.pin else { return Err("chua_bat"); };
        if self.limiter.blocked(ip, at, 5) { return Err("qua_nhieu_lan_sai"); }
        if !pin.is_some_and(|p| verifier.verify(p)) {
            self.limiter.fail(ip, at); return Err("sai_pin");
        }
        self.limiter.reset(ip);
        let key = auth::digest(token);
        self.unlocked.retain(|_, expiry| at <= *expiry);
        if self.unlocked.len() >= MAX_UNLOCKED && !self.unlocked.contains_key(&key) {
            if let Some(oldest) = self.unlocked.iter().min_by(|a, b| a.1.total_cmp(b.1)).map(|(k, _)| k.clone()) {
                self.unlocked.remove(&oldest);
            }
        }
        self.unlocked.insert(key, at + config.pin_seconds);
        Ok(())
    }

    pub(super) fn lock(&mut self, token: &str) { self.unlocked.remove(&auth::digest(token)); }
}

fn has_query_token(uri: &axum::http::Uri) -> bool {
    let mut url = reqwest::Url::parse("http://loopback.invalid/").unwrap();
    url.set_query(uri.query());
    url.query_pairs().find(|(k, _)| k == "token").is_some_and(|(_, v)| !v.is_empty())
}

pub(super) async fn middleware(State(app): State<Arc<App>>, request: Request, next: axum::middleware::Next) -> Response {
    let path = request.uri().path();
    // Các nhánh public của Python rẽ trước _require_app_login.
    let public = matches!(path, "/style.css" | "/ui/app.css" | "/ui/call.css" | "/ui/call-video.css" | "/favicon.ico" | "/api/app/autologin")
        || path.starts_with("/fonts/") || path.starts_with("/api/call/audio/out/") || path.starts_with("/api/call/audio/tap/")
        || (path == "/api/call/video/view" && has_query_token(request.uri()))
        || (path == "/api/call/video/ws" && has_query_token(request.uri()));
    let ingress_active = request.extensions().get::<IngressPrefix>().is_some_and(|p| p.0.is_some());
    let tok = auth_token_with_ingress(request.headers(), ingress_active);
    let blocked = !public && app.config.pin.is_some() && !Gate::allowed(path)
        && (ingress_active || authenticated(&app, request.headers()))
        && !app.privacy.lock().unwrap().is_unlocked(tok, app.config.pin_seconds, auth::now());
    if blocked { return error(StatusCode::LOCKED, "privacy_locked"); }
    next.run(request).await
}

pub(super) async fn status(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    Json(app.privacy.lock().unwrap().status(&app.config, auth_token(&app, &headers), auth::now())).into_response()
}

pub(super) async fn lock(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    let tok = auth_token(&app, &headers);
    let mut gate = app.privacy.lock().unwrap();
    gate.lock(tok);
    let mut status = gate.status(&app.config, tok, auth::now()); status["ok"] = json!(true);
    Json(status).into_response()
}

pub(super) async fn unlock(State(app): State<Arc<App>>, ConnectInfo(peer): ConnectInfo<SocketAddr>, request: Request) -> Response {
    if !authenticated(&app, request.headers()) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    let token = auth_token(&app, request.headers()).to_owned();
    let body = match super::send::body(request).await { Ok(body) => body, Err(error) => return error };
    tokio::task::spawn_blocking(move || {
        // Kiểm lại sau khi chờ blocking pool để không dùng phiên vừa bị thu hồi.
        if app.ingress_prefix.is_none() && !app.auth.lock().unwrap().validate(&token, &app.config.username, auth::now()) {
            return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
        }
        let mut gate = app.privacy.lock().unwrap();
        match gate.unlock(&app.config, &token, body["pin"].as_str(), peer.ip(), auth::now()) {
            Ok(()) => { let mut status = gate.status(&app.config, &token, auth::now()); status["ok"] = json!(true); Json(status).into_response() },
            Err(code) => error(match code { "chua_bat" => StatusCode::BAD_REQUEST, "qua_nhieu_lan_sai" => StatusCode::TOO_MANY_REQUESTS, _ => StatusCode::UNAUTHORIZED }, code),
        }
    }).await.unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_expiry_status_does_not_extend_and_failures_are_independent() {
        let root = crate::test_support::Fixture::new();
        let config = root.config(&[("ZALO_PC_APP_PIN", "fake-pin"), ("ZALO_PC_APP_PIN_MINUTES", "1")]).unwrap();
        let mut gate = Gate::default(); let ip = "127.0.0.1".parse().unwrap();
        for _ in 0..5 { assert_eq!(gate.unlock(&config, "fake-token", Some("wrong"), ip, 1000.0), Err("sai_pin")); }
        assert_eq!(gate.unlock(&config, "fake-token", Some("fake-pin"), ip, 1000.0), Err("qua_nhieu_lan_sai"));
        gate.unlock(&config, "fake-token", Some("fake-pin"), ip, 1900.0).unwrap();
        assert_eq!(gate.status(&config, "fake-token", 1950.0)["seconds_left"], 10);
        assert!(!gate.is_unlocked("fake-token", 60.0, 1961.0));
        gate.unlock(&config, "fake-token", Some("fake-pin"), ip, 2000.0).unwrap();
        assert!(!gate.is_unlocked("other-token", 60.0, 2050.0));
        assert!(gate.is_unlocked("fake-token", 60.0, 2050.0));
        assert_eq!(gate.status(&config, "fake-token", 2061.0)["seconds_left"], 49);
        gate.lock("fake-token"); assert_eq!(gate.status(&config, "fake-token", 2061.0)["unlocked"], false);
        assert!(!Gate::allowed("/ui/../api/contacts"));
    }

    #[test]
    fn unlocked_tokens_are_pruned_when_expired_and_capped() {
        let root = crate::test_support::Fixture::new();
        let config = root.config(&[("ZALO_PC_APP_PIN", "fake-pin"), ("ZALO_PC_APP_PIN_MINUTES", "1")]).unwrap();
        let mut gate = Gate::default();
        let ip: IpAddr = "127.0.0.1".parse().unwrap();
        for i in 0..(MAX_UNLOCKED + 40) {
            gate.unlock(&config, &format!("tok-{i}"), Some("fake-pin"), ip, 1000.0).unwrap();
        }
        assert_eq!(gate.unlocked.len(), MAX_UNLOCKED);
        gate.unlock(&config, "late", Some("fake-pin"), ip, 100_000.0).unwrap();
        assert_eq!(gate.unlocked.len(), 1, "mục hết hạn phải được dọn");
    }

    #[test]
    fn has_query_token_uses_first_token_parameter() {
        assert!(!has_query_token(&"/api/call/video/view?token=&token=1&call_id=7".parse().unwrap()));
        assert!(has_query_token(&"/api/call/video/view?token=abc".parse().unwrap()));
    }

    #[tokio::test]
    async fn pin_blocks_duplicate_empty_token_bypass_on_video_view() {
        let root = crate::test_support::Fixture::new();
        let app = super::super::router(root.config(&[("ZALO_PC_APP_PIN", "fake-pin")]).unwrap());
        let cookie = super::super::tests::login_ok(&app).await;
        let (code, _, body) = super::super::tests::send(&app, "GET", "/api/call/video/view?token=&token=1&call_id=7", &cookie, "").await;
        assert_eq!((code, body), (423, json!({"error":"privacy_locked"})));
    }
}
