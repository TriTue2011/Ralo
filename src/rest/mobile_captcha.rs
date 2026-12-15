//! Captcha kéo trượt khi đăng nhập chế độ Điện thoại (Zalo mã 2060, 14/12).
//!
//! App Android (APK 26.11.02) mở `secureUrl` (zmcaptcha.zaloapp.com) trong webview `LoginSecurityQuestionWebView`:
//! đặt cookie `<host>_zlink3rd` = url và `<host>_zacc_session` = sessionToken (q1f.java), gắn cầu nối
//! `ZaloJavaScriptInterface.jsCall(a, b, c, data, e)` (LoginInterface.java) — `data` là JSON
//! `{error_code, data: {captchaToken}}`; app đăng nhập lại kèm `captchaToken` (LoginPhoneNumberView.java:639-664).
//!
//! Trình duyệt không đặt được cookie cho tên miền Zalo, nên Ralo đứng giữa: tải trang + mọi yêu cầu cùng máy chủ Captcha qua
//! `/api/mobile/captcha/p/…` (gắn cookie như webview), chèn cầu nối JS giả lập để bắt `captchaToken`. Chỉ proxy ĐÚNG máy
//! chủ của trang Captcha đang chờ; cần đăng nhập Ralo.

use std::sync::Arc;

use axum::{
    Json,
    body::Body,
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

use super::{App, authenticated, error};

const PROXY: &str = "/api/mobile/captcha/p";
const UA: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 26_3_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148 Zalo iOS";

/// Tách `https://host` và đường dẫn+truy vấn của url trang Captcha.
pub(super) fn split_origin(url: &str) -> Option<(String, String)> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if host.is_empty() || !host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
        return None;
    }
    Some((format!("https://{host}"), path.to_owned()))
}

fn host_of(origin: &str) -> &str {
    origin.trim_start_matches("https://")
}

/// Cookie gửi lên máy chủ Captcha: hai cookie app đặt + cookie máy chủ đặt thêm trong phiên proxy.
fn cookie_header(p: &crate::mobile::CaptchaPending, origin: &str) -> String {
    let host = host_of(origin);
    let mut parts = vec![
        format!("{host}_zlink3rd={}", p.challenge.url),
        format!("{host}_zacc_session={}", p.challenge.session_token),
    ];
    parts.extend(p.cookies.iter().map(|(k, v)| format!("{k}={v}")));
    parts.join("; ")
}

/// Đổi mọi tham chiếu tới máy chủ Captcha thành đường proxy của Ralo (HTML/JS/CSS/JSON).
pub(super) fn rewrite_text(text: &str, origin: &str, is_html: bool) -> String {
    let mut out = text.replace(origin, PROXY);
    if is_html {
        for attr in ["src=\"/", "href=\"/", "action=\"/", "src='/", "href='/", "action='/"] {
            let fixed = format!("{}{PROXY}/", &attr[..attr.len() - 1]);
            out = out.replace(attr, &fixed);
        }
        // Không nhân đôi tiền tố cho đường đã là proxy hay giao thức tương đối (//cdn…).
        out = out.replace(&format!("{PROXY}/{}", PROXY.trim_start_matches('/')), PROXY);
        out = out.replace(&format!("{PROXY}//"), "//");
    }
    out
}

/// Cầu nối JS giả lập webview app + vá fetch/XHR để mọi yêu cầu cùng máy chủ đi qua proxy.
pub(super) fn shim(origin: &str, p: &crate::mobile::CaptchaPending) -> String {
    let host = host_of(origin);
    let js_str = |s: &str| serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into());
    format!(
        r#"<script>(function(){{var P={proxy},H={origin};
try{{document.cookie={c1}+"; path=/";document.cookie={c2}+"; path=/";}}catch(e){{}}
function fix(u){{try{{if(typeof u!=="string")return u;if(u.indexOf("/api/mobile/captcha/")===0)return u;
if(u.indexOf(H)===0)return P+u.slice(H.length);var o=location.origin;if(u.indexOf(o+"/")===0&&u.indexOf(o+P)!==0)return P+u.slice(o.length);
if(u.charAt(0)==="/"&&u.charAt(1)!=="/")return P+u;}}catch(e){{}}return u;}}
var of=window.fetch;if(of)window.fetch=function(u,o){{if(typeof u==="string")u=fix(u);else if(u&&u.url)u=new Request(fix(u.url),u);return of.call(this,u,o);}};
var oo=XMLHttpRequest.prototype.open;XMLHttpRequest.prototype.open=function(m,u){{var a=Array.prototype.slice.call(arguments);a[1]=fix(u);return oo.apply(this,a);}};
function done(j){{try{{(window.opener||window.parent).postMessage({{ralo_captcha:j}},location.origin);}}catch(x){{}}
document.body.innerHTML='<p style="font:18px sans-serif;padding:24px;line-height:1.5">'+(j.ok?"Đã xác minh Captcha. Ralo đang đăng nhập tiếp, cửa sổ này tự đóng.":"Captcha chưa đạt: "+(j.error||"")+". Đóng cửa sổ và bấm Đăng nhập để thử lại.")+'</p>';}}
window.ZaloJavaScriptInterface={{jsCall:function(a,b,c,d,e){{fetch("/api/mobile/captcha/result",{{method:"POST",credentials:"same-origin",headers:{{"content-type":"application/json"}},body:JSON.stringify({{data:String(d==null?"":d)}})}}).then(function(r){{return r.json();}}).then(done,function(){{done({{ok:false,error:"mất kết nối Ralo"}});}});}}}};
}})();</script>"#,
        proxy = js_str(PROXY),
        origin = js_str(origin),
        c1 = js_str(&format!("{host}_zlink3rd={}", p.challenge.url)),
        c2 = js_str(&format!("{host}_zacc_session={}", p.challenge.session_token)),
    )
}

fn pending_or_err(app: &App) -> Result<(crate::mobile::CaptchaPending, String, String), Response> {
    let Some(p) = app.zalo.mobile.captcha_pending() else {
        return Err(error(StatusCode::NOT_FOUND, "khong_co_captcha_dang_cho (đăng nhập lại để máy chủ cấp Captcha mới)"));
    };
    let Some((origin, path)) = split_origin(&p.challenge.url) else {
        return Err(error(StatusCode::BAD_GATEWAY, "dia_chi_captcha_khong_hop_le"));
    };
    Ok((p, origin, path))
}

fn parse_set_cookies(headers: &reqwest::header::HeaderMap) -> Vec<(String, String)> {
    headers
        .get_all(reqwest::header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .filter_map(|v| {
            let first = v.split(';').next()?.trim();
            let (k, val) = first.split_once('=')?;
            (!k.trim().is_empty()).then(|| (k.trim().to_owned(), val.trim().to_owned()))
        })
        .collect()
}

/// Tải một tài nguyên của máy chủ Captcha (gắn cookie như webview) rồi trả về trình duyệt đã viết lại đường dẫn.
async fn forward(app: &App, method: reqwest::Method, path_query: &str, body: Vec<u8>, content_type: Option<String>, is_page: bool) -> Response {
    let (p, origin, _) = match pending_or_err(app) {
        Ok(v) => v,
        Err(e) => return e,
    };
    if !path_query.starts_with('/') || path_query.contains("..") {
        return error(StatusCode::BAD_REQUEST, "duong_dan_khong_hop_le");
    }
    let client = match app.zalo.mobile.http_client() {
        Ok(c) => c,
        Err(e) => return error(StatusCode::BAD_GATEWAY, &e.to_string()),
    };
    let mut req = client
        .request(method, format!("{origin}{path_query}"))
        .header(reqwest::header::COOKIE, cookie_header(&p, &origin))
        .header(reqwest::header::USER_AGENT, UA)
        .header(reqwest::header::REFERER, p.challenge.url.clone())
        .header("Origin", origin.clone());
    if let Some(ct) = content_type {
        req = req.header(reqwest::header::CONTENT_TYPE, ct);
    }
    if !body.is_empty() {
        req = req.body(body);
    }
    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => return error(StatusCode::BAD_GATEWAY, &format!("khong_tai_duoc_trang_captcha: {e}")),
    };
    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    app.zalo.mobile.captcha_remember_cookies(&parse_set_cookies(resp.headers()));
    let location = resp
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .map(|l| rewrite_text(l, &origin, false))
        .map(|l| if l.starts_with('/') && !l.starts_with(PROXY) { format!("{PROXY}{l}") } else { l });
    let ct = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_owned();
    let bytes = match resp.bytes().await {
        Ok(b) => b.to_vec(),
        Err(e) => return error(StatusCode::BAD_GATEWAY, &format!("doc_trang_captcha_loi: {e}")),
    };
    let lower = ct.to_ascii_lowercase();
    let is_html = lower.contains("text/html");
    let is_text = is_html || lower.contains("javascript") || lower.contains("text/css") || lower.contains("json");
    let out: Vec<u8> = if is_text {
        let text = String::from_utf8_lossy(&bytes);
        let mut t = rewrite_text(&text, &origin, is_html);
        if is_html && is_page {
            let s = shim(&origin, &p);
            t = match t.find("<head>") {
                Some(i) => format!("{}{s}{}", &t[..i + 6], &t[i + 6..]),
                None => format!("{s}{t}"),
            };
        }
        t.into_bytes()
    } else {
        bytes
    };
    let mut r = Response::new(Body::from(out));
    *r.status_mut() = status;
    if let Ok(v) = HeaderValue::from_str(&ct) {
        r.headers_mut().insert(header::CONTENT_TYPE, v);
    }
    if let Some(l) = location.and_then(|l| HeaderValue::from_str(&l).ok()) {
        r.headers_mut().insert(header::LOCATION, l);
    }
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// GET /api/mobile/captcha/view — trang Captcha (đã chèn cầu nối) cho người dùng kéo.
pub(super) async fn view(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let (_, _, path) = match pending_or_err(&app) {
        Ok(v) => v,
        Err(e) => return e,
    };
    // Chuyển sang đúng đường proxy của trang để đường dẫn tương đối trong trang (vd. "js/a.js") cũng đi qua proxy.
    let mut r = StatusCode::FOUND.into_response();
    if let Ok(v) = HeaderValue::from_str(&format!("{PROXY}{path}")) {
        r.headers_mut().insert(header::LOCATION, v);
    }
    r
}

/// /api/mobile/captcha/p/{*path} — mọi yêu cầu cùng máy chủ Captcha (ảnh ghép, script, gọi kiểm tra kéo trượt).
pub(super) async fn proxy(State(app): State<Arc<App>>, request: Request) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let method = match reqwest::Method::from_bytes(request.method().as_str().as_bytes()) {
        Ok(m) => m,
        Err(_) => return error(StatusCode::METHOD_NOT_ALLOWED, "phuong_thuc_khong_hop_le"),
    };
    let uri = request.uri().clone();
    let path = uri.path().strip_prefix(PROXY).unwrap_or("/");
    let path_query = match uri.query() {
        Some(q) => format!("{}?{q}", if path.is_empty() { "/" } else { path }),
        None => if path.is_empty() { "/".to_owned() } else { path.to_owned() },
    };
    let content_type = request.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let body = match super::read_body(request.into_body(), 256 * 1024).await {
        Ok(b) => b.to_vec(),
        Err(e) => return e.response("than_qua_lon"),
    };
    let is_page = method == reqwest::Method::GET && path_query.split('?').next().is_some_and(|p| !p.contains('.'));
    forward(&app, method, &path_query, body, content_type, is_page).await
}

/// Đọc `captchaToken` từ chuỗi `data` trang Captcha gửi qua `jsCall` (dạng app nhận ở onActivityResult 65433).
pub(super) fn token_from_result(data: &str) -> Result<String, String> {
    let v: Value = serde_json::from_str(data.trim()).map_err(|_| "ket_qua_captcha_khong_phai_json".to_owned())?;
    let ec = v.get("error_code").and_then(Value::as_i64).unwrap_or(0);
    if ec != 0 {
        return Err(v.get("error_message").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned).unwrap_or_else(|| format!("ma_loi_{ec}")));
    }
    v.get("data")
        .and_then(|d| d.get("captchaToken"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "khong_co_captchaToken".to_owned())
}

/// POST /api/mobile/captcha/result {data} — cầu nối JS gửi kết quả; trả `captcha_token` cho WebUI đăng nhập lại.
pub(super) async fn result(State(app): State<Arc<App>>, request: Request) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match super::send::body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let data = body.get("data").and_then(Value::as_str).unwrap_or("");
    match token_from_result(data) {
        Ok(token) => {
            app.zalo.mobile.captcha_clear();
            Json(json!({"ok": true, "captcha_token": token})).into_response()
        }
        Err(e) => Json(json!({"ok": false, "error": e})).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_origin_and_rewrite_keep_proxy_scoped_to_captcha_host() {
        let (o, p) = split_origin("https://zmcaptcha.zaloapp.com/slide-captcha?x=1").unwrap();
        assert_eq!(o, "https://zmcaptcha.zaloapp.com");
        assert_eq!(p, "/slide-captcha?x=1");
        assert!(split_origin("http://zmcaptcha.zaloapp.com/").is_none());
        assert!(split_origin("https://bad host/").is_none());
        let html = r#"<script src="/static/a.js"></script><img src="https://zmcaptcha.zaloapp.com/img/p.png"><script src="//cdn.x/b.js"></script>"#;
        let out = rewrite_text(html, "https://zmcaptcha.zaloapp.com", true);
        assert!(out.contains(r#"src="/api/mobile/captcha/p/static/a.js""#), "{out}");
        assert!(out.contains(r#"src="/api/mobile/captcha/p/img/p.png""#), "{out}");
        assert!(out.contains(r#"src="//cdn.x/b.js""#), "{out}");
    }

    #[test]
    fn token_from_result_reads_app_bridge_payload() {
        assert_eq!(token_from_result(r#"{"error_code":0,"data":{"captchaToken":"abc"}}"#).unwrap(), "abc");
        assert_eq!(token_from_result(r#"{"error_code":-3,"error_message":"Sai"}"#).unwrap_err(), "Sai");
        assert!(token_from_result("khong-json").is_err());
        assert!(token_from_result(r#"{"error_code":0,"data":{}}"#).is_err());
    }
}
