use axum::http::{HeaderMap, Method, header};
use serde_json::Value;

pub(super) fn is_ralo_client(headers: &HeaderMap) -> bool {
    let Some(ua) = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    ua.split_ascii_whitespace().any(|tok| {
        tok.strip_prefix("RaloClient/").is_some_and(|v| {
            !v.is_empty()
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        })
    })
}

fn matches_prefix_or_exact(path: &str, base: &str) -> bool {
    path == base || path.strip_prefix(base).is_some_and(|rest| rest.starts_with('/'))
}

pub(super) fn is_blocked_for_client(method: &Method, path: &str) -> bool {
    if matches_prefix_or_exact(path, "/api/settings/ha_devices")
        || matches_prefix_or_exact(path, "/api/webhooks")
        || matches_prefix_or_exact(path, "/api/settings/devices")
        || matches_prefix_or_exact(path, "/api/call/say")
        || matches_prefix_or_exact(path, "/api/desktop/devices")
        || matches_prefix_or_exact(path, "/api/proxy")
        || matches_prefix_or_exact(path, "/classic")
        || matches_prefix_or_exact(path, "/api/retention")
        || matches_prefix_or_exact(path, "/api/backup")
    {
        return true;
    }
    if method == &Method::POST
        && path.starts_with("/api/account/")
        && path.ends_with("/mode")
        && path.len() > "/api/account//mode".len()
    {
        return true;
    }
    if method == &Method::POST && matches_prefix_or_exact(path, "/api/accounts/mobile") {
        return true;
    }
    false
}

pub(super) fn validate_client_call_payload(body: &Value) -> Result<(), &'static str> {
    if let Some(val) = body.get("ha_device") {
        if !val.is_null() {
            let Some(s) = val.as_str() else {
                return Err("client_chi_dung_thiet_bi_cuc_bo");
            };
            if !s.trim().is_empty() {
                return Err("client_chi_dung_thiet_bi_cuc_bo");
            }
        }
    }
    if body
        .get("mode")
        .and_then(Value::as_str)
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("auto"))
    {
        return Err("client_chi_dung_thiet_bi_cuc_bo");
    }
    for key in ["mic_url", "speaker_url", "camera_url", "camera_sub_url", "source"] {
        if let Some(val) = body.get(key) {
            if val.is_null() {
                continue;
            }
            let Some(s) = val.as_str() else {
                return Err("client_chi_dung_thiet_bi_cuc_bo");
            };
            let t = s.trim();
            if !t.is_empty() && !t.eq_ignore_ascii_case("off") && !t.eq_ignore_ascii_case("browser") {
                return Err("client_chi_dung_thiet_bi_cuc_bo");
            }
        }
    }
    Ok(())
}

fn has_browser_cam(body: &Value) -> bool {
    body.get("camera_url")
        .or_else(|| body.get("source"))
        .and_then(Value::as_str)
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("browser"))
}

pub(super) fn validate_client_media_command(
    action: &str,
    target: &str,
    forced: Option<&str>,
    body: &Value,
) -> Result<(), &'static str> {
    validate_client_call_payload(body)?;
    if action == "standby" {
        return Err("client_chi_dung_thiet_bi_cuc_bo");
    }
    if action == "start" {
        if forced.is_none() && !(target == "video" && has_browser_cam(body)) {
            return Err("client_chi_dung_thiet_bi_cuc_bo");
        }
        if matches!(forced, Some("video" | "upgrade")) && !has_browser_cam(body) {
            return Err("client_chi_dung_thiet_bi_cuc_bo");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddr;
    use axum::{
        Router,
        body::{Body, to_bytes},
        extract::ConnectInfo,
        http::{HeaderValue, Request as HttpRequest},
    };
    use serde_json::json;
    use tower::ServiceExt;

    #[test]
    fn is_ralo_client_validates_user_agent_token() {
        let with_ua = |ua: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::USER_AGENT, HeaderValue::from_str(ua).unwrap());
            headers
        };
        assert!(!is_ralo_client(&HeaderMap::new()));
        assert!(!is_ralo_client(&with_ua("Mozilla/5.0 Chrome/120")));
        assert!(!is_ralo_client(&with_ua("RaloClient/")));
        assert!(!is_ralo_client(&with_ua("MyRaloClient/1.0")));
        assert!(!is_ralo_client(&with_ua("RaloClient/1.0/extra")));
        assert!(!is_ralo_client(&with_ua("RaloClient/1.0;extra")));
        assert!(is_ralo_client(&with_ua("RaloClient/1")));
        assert!(is_ralo_client(&with_ua("Mozilla/5.0 RaloClient/1.2_beta-3")));
    }

    #[test]
    fn client_duoc_chinh_ai_va_tu_dong() {
        // 18/12 chủ máy: «tôi muốn apk và exe đều làm được chỉnh AI và tự động»
        for path in [
            "/api/automation",
            "/api/ai",
            "/api/ai/sources",
            "/api/ai/autoreply",
            "/api/svc/get_auto_reply_list",
            "/api/svc/create_auto_reply",
            "/api/svc/update_auto_reply",
            "/api/svc/delete_auto_reply",
        ] {
            assert!(!is_blocked_for_client(&Method::GET, path), "{path}");
            assert!(!is_blocked_for_client(&Method::POST, path), "{path}");
        }
    }

    #[test]
    fn is_blocked_for_client_matches_routes_and_methods() {
        for path in [
            "/api/settings/ha_devices",
            "/api/settings/ha_devices/sub",
            "/api/webhooks",
            "/api/webhooks/test",
            "/api/settings/devices",
            "/api/call/say",
            "/api/desktop/devices",
            "/api/proxy",
            "/classic",
            "/classic/index.html",
            "/api/retention",
            "/api/retention/run",
            "/api/backup",
            "/api/backup/drive",
        ] {
            assert!(is_blocked_for_client(&Method::GET, path), "{path}");
            assert!(is_blocked_for_client(&Method::POST, path), "{path}");
        }
        assert!(is_blocked_for_client(&Method::POST, "/api/account/u1/mode"));
        assert!(!is_blocked_for_client(&Method::GET, "/api/account/u1/mode"));
        assert!(!is_blocked_for_client(&Method::POST, "/api/account//mode"));
        assert!(is_blocked_for_client(&Method::POST, "/api/accounts/mobile"));
        assert!(is_blocked_for_client(&Method::POST, "/api/accounts/mobile/login"));
        assert!(!is_blocked_for_client(&Method::GET, "/api/accounts/mobile"));

        for path in [
            "/api/status",
            "/api/calls",
            "/api/auto-delete",
            "/api/app/status",
            "/api/air",
            "/api/backups",
            "/classical",
        ] {
            assert!(!is_blocked_for_client(&Method::GET, path), "{path}");
            assert!(!is_blocked_for_client(&Method::POST, path), "{path}");
        }
    }

    #[test]
    fn validate_client_call_payload_rejects_server_sources() {
        assert_eq!(validate_client_call_payload(&json!({})), Ok(()));
        assert_eq!(
            validate_client_call_payload(&json!({
                "ha_device": "",
                "mic_url": "off",
                "speaker_url": "",
                "camera_url": "BROWSER",
                "camera_sub_url": null,
                "source": "browser"
            })),
            Ok(())
        );
        for bad in [
            json!({"ha_device": "cam.front"}),
            json!({"ha_device": 123}),
            json!({"mode": "auto"}),
            json!({"mode": "AUTO"}),
            json!({"mic_url": "rtsp://127.0.0.1/mic"}),
            json!({"speaker_url": "http://127.0.0.1/spk"}),
            json!({"camera_url": "/dev/video0"}),
            json!({"camera_sub_url": "test"}),
            json!({"source": "rtsp://cam"}),
            json!({"mic_url": 42}),
        ] {
            assert_eq!(
                validate_client_call_payload(&bad),
                Err("client_chi_dung_thiet_bi_cuc_bo"),
                "{bad}"
            );
        }
    }

    #[test]
    fn validate_client_media_command_enforces_standby_and_start_rules() {
        assert_eq!(
            validate_client_media_command("standby", "both", None, &json!({})),
            Err("client_chi_dung_thiet_bi_cuc_bo")
        );
        assert_eq!(
            validate_client_media_command("start", "mic", None, &json!({})),
            Err("client_chi_dung_thiet_bi_cuc_bo")
        );
        assert_eq!(
            validate_client_media_command("start", "video", None, &json!({})),
            Err("client_chi_dung_thiet_bi_cuc_bo")
        );
        assert_eq!(
            validate_client_media_command("start", "video", None, &json!({"camera_url": "browser"})),
            Ok(())
        );
        assert_eq!(
            validate_client_media_command("start", "video", None, &json!({"source": "browser"})),
            Ok(())
        );
        assert_eq!(
            validate_client_media_command("start", "video", Some("video"), &json!({})),
            Err("client_chi_dung_thiet_bi_cuc_bo")
        );
        assert_eq!(
            validate_client_media_command(
                "start",
                "video",
                Some("video"),
                &json!({"camera_url": "browser"})
            ),
            Ok(())
        );
        assert_eq!(
            validate_client_media_command("stop", "video", Some("video"), &json!({})),
            Ok(())
        );
        assert_eq!(
            validate_client_media_command("gain", "mic", None, &json!({"level": 50})),
            Ok(())
        );
        assert_eq!(
            validate_client_media_command("start", "upgrade", Some("upgrade"), &json!({})),
            Err("client_chi_dung_thiet_bi_cuc_bo")
        );
        assert_eq!(
            validate_client_media_command(
                "start",
                "upgrade",
                Some("upgrade"),
                &json!({"camera_url": "browser"})
            ),
            Ok(())
        );
        assert_eq!(
            validate_client_media_command("request", "upgrade", Some("upgrade"), &json!({})),
            Ok(())
        );
        assert_eq!(
            validate_client_media_command(
                "accept",
                "upgrade",
                Some("upgrade"),
                &json!({"camera_url": "rtsp://cam"})
            ),
            Err("client_chi_dung_thiet_bi_cuc_bo")
        );
    }

    async fn send_ua(
        app: &Router,
        method: &str,
        path: &str,
        cookie: &str,
        ua: &str,
        body: impl Into<Body>,
    ) -> (u16, HeaderMap, Value) {
        let mut builder = HttpRequest::builder()
            .method(method)
            .uri(path)
            .header(header::COOKIE, cookie);
        if !ua.is_empty() {
            builder = builder.header(header::USER_AGENT, ua);
        }
        let mut request = builder.body(body.into()).unwrap();
        request
            .extensions_mut()
            .insert(ConnectInfo("127.0.0.1:1234".parse::<SocketAddr>().unwrap()));
        let response = app.clone().oneshot(request).await.unwrap();
        let code = response.status().as_u16();
        let headers = response.headers().clone();
        let raw = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let json_body = if raw.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&raw)
                .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).into_owned()))
        };
        (code, headers, json_body)
    }

    #[tokio::test]
    async fn ralo_client_blocks_sensitive_routes_and_keeps_browser_unchanged() {
        let root = crate::test_support::Fixture::new();
        let app = super::super::router(root.config(&[]).unwrap());
        let cookie = super::super::tests::login_ok(&app).await;

        let browser_ua = "Mozilla/5.0";
        let client_ua = "RaloClient/1";

        let (code, _, status) = send_ua(&app, "GET", "/api/app/status", &cookie, browser_ua, "").await;
        assert_eq!(code, 200);
        assert!(status.get("client").is_none(), "{status}");
        for path in [
            "/api/settings/ha_devices",
            "/api/webhooks",
            "/api/settings/devices",
            "/api/ai/sources",
        ] {
            // Chỉ kiểm bộ chặn client KHÔNG chặn trình duyệt. Handler có thể tự đòi thêm điều kiện
            // (ha_devices đòi đã đăng nhập Zalo ⇒ 401 trong fixture), việc đó không thuộc client_guard.
            let (code, _, resp) = send_ua(&app, "GET", path, &cookie, browser_ua, "").await;
            assert_ne!(resp, json!({"error": "client_khong_duoc_phep"}), "browser GET {path}");
            assert!(code == 200 || code == 401, "browser GET {path}: {code} {resp}");
        }

        let (code, _, status) = send_ua(&app, "GET", "/api/app/status", &cookie, client_ua, "").await;
        assert_eq!(code, 200);
        assert_eq!(status["client"], true, "{status}");

        for (method, path, body) in [
            ("GET", "/api/settings/ha_devices", ""),
            ("POST", "/api/settings/ha_devices", "{}"),
            ("GET", "/api/webhooks", ""),
            ("POST", "/api/webhooks", "{}"),
            ("POST", "/api/webhooks/test", "{}"),
            ("GET", "/api/settings/devices", ""),
            ("POST", "/api/settings/devices", "{}"),
            ("POST", "/api/call/say", "{}"),
            ("GET", "/api/desktop/devices", ""),
            ("POST", "/api/account/u1/mode", "{}"),
            ("POST", "/api/accounts/mobile", "{}"),
            ("GET", "/api/proxy", ""),
            ("GET", "/classic", ""),
            ("GET", "/api/retention", ""),
            ("GET", "/api/backup", ""),
        ] {
            let (code, _, resp) = send_ua(&app, method, path, &cookie, client_ua, body).await;
            assert_eq!(
                (code, resp),
                (403, json!({"error": "client_khong_duoc_phep"})),
                "{method} {path}"
            );
        }

        assert_eq!(send_ua(&app, "GET", "/api/status", &cookie, client_ua, "").await.0, 200);
        // Chủ máy 18/12: app client được chỉnh AI + Tự động hoá.
        assert_ne!(send_ua(&app, "GET", "/api/ai/sources", &cookie, client_ua, "").await.0, 403);
        assert_ne!(send_ua(&app, "GET", "/api/ai/autoreply", &cookie, client_ua, "").await.0, 403);
        assert_ne!(send_ua(&app, "GET", "/api/auto-delete", &cookie, client_ua, "").await.0, 403);
        assert_ne!(send_ua(&app, "GET", "/api/account/u1/mode", &cookie, client_ua, "").await.0, 403);

        let fake = crate::test_support::FakeZalo::spawn(Router::new().fallback(|| async { "{}" })).await;
        let call_root = crate::test_support::Fixture::new();
        crate::storage::write_private_atomic(
            &call_root.0.join("session.json"),
            br#"{"zpw_sek":"fake-cookie","zpw_enk":"MDEyMzQ1Njc4OWFiY2RlZg==","uid":"fake-own","client":"pc","device_id":"synthetic-device"}"#,
        )
        .unwrap();
        let call_app = super::super::router_with_endpoints(
            call_root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
            crate::zalo::http::ZaloEndpoints::loopback(fake.addr),
        );
        let call_cookie = super::super::tests::login_ok(&call_app).await;

        assert_eq!(send_ua(&call_app, "GET", "/api/calls", &call_cookie, client_ua, "").await.0, 200);

        for (path, payload) in [
            ("/api/call/request", json!({"callee_id": "200", "camera_url": "rtsp://127.0.0.1/cam"})),
            ("/api/call/request", json!({"callee_id": "200", "ha_device": "cam.front"})),
            ("/api/call/request", json!({"callee_id": "200", "mode": "auto"})),
            ("/api/call/answer", json!({"call_id": 777, "mic_url": "rtsp://127.0.0.1/mic"})),
            ("/api/call/answer", json!({"call_id": 777, "ha_device": "mic.desk"})),
            ("/api/call/answer", json!({"call_id": 777, "mode": "auto"})),
            ("/api/call/media", json!({"action": "start", "target": "video", "source": "rtsp://127.0.0.1/cam"})),
            ("/api/call/media", json!({"action": "gain", "target": "mic", "level": 10, "ha_device": "mic.desk"})),
            ("/api/call/media", json!({"action": "gain", "target": "mic", "level": 10, "mode": "auto"})),
            ("/api/call/media", json!({"action": "standby", "standby_mic_url": "browser"})),
            ("/api/call/video", json!({"source": "rtsp://127.0.0.1/cam"})),
            ("/api/call/video", json!({"ha_device": "cam.front"})),
            ("/api/call/video", json!({"mode": "auto"})),
            ("/api/call/video", json!({"action": "standby"})),
            ("/api/call/upgrade_video", json!({"action": "start"})),
        ] {
            let (code, _, resp) = send_ua(
                &call_app,
                "POST",
                path,
                &call_cookie,
                client_ua,
                payload.to_string(),
            )
            .await;
            assert_eq!(
                (code, resp),
                (403, json!({"error": "client_chi_dung_thiet_bi_cuc_bo"})),
                "{path} {payload}"
            );
        }
    }
}
