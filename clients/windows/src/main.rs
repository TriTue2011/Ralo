#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::path::Path;

const APP_VERSION: &str = "0.2.52";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Edg/131.0.0.0 RaloClient/0.2.52";

#[cfg(any(target_os = "windows", test))]
const WIN_ICON_PNG: &[u8] = include_bytes!("../assets/app-icon.png");

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct ServerConfig {
    server_url: String,
}

fn split_scheme(url: &str) -> Option<(&str, &str)> {
    let idx = url.find("://")?;
    let scheme = &url[..idx];
    let rest = &url[idx + 3..];
    Some((scheme, rest))
}

fn validate_port(port_str: &str) -> Result<(), String> {
    if port_str.is_empty() {
        return Err("Cổng máy chủ không được để trống.".to_owned());
    }
    if !port_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Cổng máy chủ không hợp lệ (cần từ 1 đến 65535).".to_owned());
    }
    let port: u16 = port_str
        .parse()
        .map_err(|_| "Cổng máy chủ không hợp lệ (cần từ 1 đến 65535).".to_owned())?;
    if port == 0 {
        return Err("Cổng máy chủ phải từ 1 đến 65535.".to_owned());
    }
    Ok(())
}

fn validate_authority(authority: &str) -> Result<String, String> {
    if authority.is_empty() {
        return Err("Thiếu tên miền hoặc địa chỉ IP máy chủ.".to_owned());
    }
    if authority.contains('@') {
        return Err("Không cho phép nhúng tài khoản/mật khẩu trong URL máy chủ.".to_owned());
    }

    if let Some(after_open) = authority.strip_prefix('[') {
        let close_idx = after_open
            .find(']')
            .ok_or_else(|| "Địa chỉ IPv6 thiếu dấu ']'. ".trim().to_owned())?;
        let ipv6_host = &after_open[..close_idx];
        if ipv6_host.is_empty() {
            return Err("Địa chỉ IPv6 không hợp lệ.".to_owned());
        }
        let tail = &after_open[close_idx + 1..];
        if tail.is_empty() {
            return Ok(format!("[{}]", ipv6_host.to_ascii_lowercase()));
        }
        let port_str = tail
            .strip_prefix(':')
            .ok_or_else(|| "Định dạng địa chỉ máy chủ không hợp lệ.".to_owned())?;
        validate_port(port_str)?;
        return Ok(format!("[{}]:{port_str}", ipv6_host.to_ascii_lowercase()));
    }

    if let Some(colon_idx) = authority.find(':') {
        let host = &authority[..colon_idx];
        let port_str = &authority[colon_idx + 1..];
        if host.is_empty() {
            return Err("Thiếu tên miền hoặc địa chỉ IP máy chủ.".to_owned());
        }
        if port_str.contains(':') {
            return Err("Địa chỉ IPv6 cần đặt trong ngoặc vuông [..].".to_owned());
        }
        validate_port(port_str)?;
        Ok(format!("{}:{port_str}", host.to_ascii_lowercase()))
    } else {
        Ok(authority.to_ascii_lowercase())
    }
}

fn normalize_server_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Vui lòng nhập địa chỉ máy chủ.".to_owned());
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err("Địa chỉ máy chủ không được chứa khoảng trắng.".to_owned());
    }
    if trimmed.contains('#') {
        return Err("Địa chỉ máy chủ không được chứa đoạn '#...'.".to_owned());
    }

    let (raw_scheme, rest) = split_scheme(trimmed)
        .ok_or_else(|| "Địa chỉ máy chủ phải bắt đầu bằng https:// hoặc http://.".to_owned())?;
    let scheme = raw_scheme.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return Err("Chỉ hỗ trợ giao thức https:// hoặc http://.".to_owned());
    }

    if rest.contains('?') {
        return Err("Địa chỉ máy chủ không được chứa tham số truy vấn '?...'.".to_owned());
    }

    let (raw_authority, raw_path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };

    let authority = validate_authority(raw_authority)?;
    let origin = format!("{scheme}://{authority}");

    if raw_path.is_empty() || raw_path.bytes().all(|b| b == b'/') {
        Ok(origin)
    } else {
        let cleaned_path = raw_path.trim_end_matches('/');
        if cleaned_path.is_empty() {
            Ok(origin)
        } else {
            Ok(format!("{origin}{cleaned_path}"))
        }
    }
}

fn extract_origin(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let (raw_scheme, rest) = split_scheme(trimmed)?;
    let scheme = raw_scheme.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return None;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let raw_authority = &rest[..end];
    let authority = validate_authority(raw_authority).ok()?;
    Some(format!("{scheme}://{authority}"))
}

fn is_same_origin(url: &str, origin: &str) -> bool {
    match (extract_origin(url), extract_origin(origin)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

fn is_cleartext_http(url: &str) -> bool {
    url.trim().to_ascii_lowercase().starts_with("http://")
}

fn is_setup_ipc_origin(uri: &str) -> bool {
    let lower = uri.trim().to_ascii_lowercase();
    if lower == "about:blank" || lower.starts_with("data:") {
        return true;
    }
    const ALLOWED_PREFIXES: &[&str] = &[
        "http://localhost",
        "https://localhost",
        "http://wry.localhost",
        "https://wry.localhost",
    ];
    for prefix in ALLOWED_PREFIXES {
        if let Some(rest) = lower.strip_prefix(prefix) {
            if rest.is_empty()
                || rest.starts_with('/')
                || rest.starts_with(':')
                || rest.starts_with('?')
            {
                return true;
            }
        }
    }
    false
}

fn escape_html(s: &str) -> String {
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

#[cfg(any(target_os = "windows", test))]
fn decode_png_rgba(bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = decoder.read_info().ok()?;
    let buf_size = reader.output_buffer_size()?;
    let mut buf = vec![0u8; buf_size];
    let info = reader.next_frame(&mut buf).ok()?;
    let data = buf[..info.buffer_size()].to_vec();
    match info.color_type {
        png::ColorType::Rgba => Some((data, info.width, info.height)),
        png::ColorType::Rgb => {
            let mut rgba = Vec::with_capacity(data.len() / 3 * 4);
            for px in data.chunks_exact(3) {
                rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
            Some((rgba, info.width, info.height))
        }
        _ => None,
    }
}

fn setup_html(current: Option<&str>, error: Option<&str>) -> String {
    let current_escaped = current.map(escape_html).unwrap_or_default();
    let error_block = match error {
        Some(msg) if !msg.trim().is_empty() => format!(
            r##"<div class="err" role="alert">{}</div>"##,
            escape_html(msg)
        ),
        _ => String::new(),
    };

    format!(
        r##"<!DOCTYPE html>
<html lang="vi">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Ralo — Kết nối máy chủ</title>
<style>
  :root {{ color-scheme: light dark; }}
  * {{ box-sizing: border-box; }}
  body {{
    margin: 0;
    min-height: 100vh;
    display: flex;
    align-items: center;
    justify-content: center;
    font-family: "Segoe UI", system-ui, -apple-system, sans-serif;
    background: #0f172a;
    color: #e2e8f0;
    padding: 24px;
  }}
  .card {{
    width: 100%;
    max-width: 480px;
    background: #1e293b;
    border: 1px solid #334155;
    border-radius: 14px;
    padding: 28px;
    box-shadow: 0 20px 50px rgba(0, 0, 0, 0.35);
  }}
  h1 {{
    margin: 0 0 8px 0;
    font-size: 22px;
    font-weight: 600;
    color: #f8fafc;
  }}
  p.sub {{
    margin: 0 0 20px 0;
    font-size: 14px;
    line-height: 1.5;
    color: #94a3b8;
  }}
  label {{
    display: block;
    font-size: 13px;
    font-weight: 600;
    margin-bottom: 8px;
    color: #cbd5e1;
  }}
  input[type="url"] {{
    width: 100%;
    padding: 11px 13px;
    border-radius: 8px;
    border: 1px solid #475569;
    background: #0f172a;
    color: #f8fafc;
    font-size: 15px;
    outline: none;
  }}
  input[type="url"]:focus {{
    border-color: #38bdf8;
    box-shadow: 0 0 0 3px rgba(56, 189, 248, 0.2);
  }}
  .warn {{
    margin-top: 14px;
    padding: 11px 13px;
    border-radius: 8px;
    background: rgba(245, 158, 11, 0.14);
    border: 1px solid rgba(245, 158, 11, 0.45);
    color: #fde68a;
    font-size: 13px;
    line-height: 1.45;
  }}
  .err {{
    margin-top: 14px;
    padding: 11px 13px;
    border-radius: 8px;
    background: rgba(239, 68, 68, 0.16);
    border: 1px solid rgba(239, 68, 68, 0.5);
    color: #fecaca;
    font-size: 13px;
    line-height: 1.45;
  }}
  button {{
    margin-top: 18px;
    width: 100%;
    padding: 11px 16px;
    border: none;
    border-radius: 8px;
    background: #0284c7;
    color: #ffffff;
    font-size: 15px;
    font-weight: 600;
    cursor: pointer;
  }}
  button:hover {{ background: #0369a1; }}
  .ver {{
    margin-top: 16px;
    text-align: center;
    font-size: 12px;
    color: #64748b;
  }}
</style>
</head>
<body>
  <main class="card">
    <h1>Ralo Client</h1>
    <p class="sub">Nhập địa chỉ máy chủ Ralo của bạn để kết nối.</p>
    <form id="setup-form">
      <label for="server-url">Địa chỉ máy chủ</label>
      <input
        id="server-url"
        name="url"
        type="url"
        required
        autocomplete="url"
        placeholder="https://ralo.example.com"
        value="{current_escaped}"
      />
      {error_block}
      <div class="warn">
        <strong>Lưu ý bảo mật &amp; gọi thoại/video:</strong> Kết nối <code>http://</code> trong mạng LAN không được mã hóa, và trình duyệt WebView2 chặn API <code>getUserMedia</code> (micro/camera) trên các địa chỉ không dùng <code>https://</code> (trừ <code>localhost</code>). Hãy dùng <code>https://</code> nếu cần gọi thoại/video.
      </div>
      <button type="submit">Kết nối</button>
    </form>
    <div class="ver">Phiên bản {APP_VERSION}</div>
  </main>
  <script>
    (function () {{
      var form = document.getElementById("setup-form");
      var input = document.getElementById("server-url");
      form.addEventListener("submit", function (ev) {{
        ev.preventDefault();
        var url = (input.value || "").trim();
        if (window.ipc && typeof window.ipc.postMessage === "function") {{
          window.ipc.postMessage(JSON.stringify({{ type: "save_server", url: url }}));
        }}
      }});
      input.focus();
    }})();
  </script>
</body>
</html>
"##
    )
}

fn load_config(path: &Path) -> Option<ServerConfig> {
    let bytes = std::fs::read(path).ok()?;
    let cfg: ServerConfig = serde_json::from_slice(&bytes).ok()?;
    let normalized = normalize_server_url(&cfg.server_url).ok()?;
    Some(ServerConfig {
        server_url: normalized,
    })
}

fn save_config(path: &Path, cfg: &ServerConfig) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_vec_pretty(cfg)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    std::fs::write(path, json)
}

#[cfg(target_os = "windows")]
mod win_app {
    use super::*;
    use std::path::PathBuf;
    use std::sync::{
        Arc, RwLock,
        atomic::{AtomicBool, Ordering},
    };
    use tao::{
        dpi::{LogicalSize, Size},
        event::{Event, StartCause, WindowEvent},
        event_loop::{ControlFlow, EventLoopBuilder},
        platform::windows::WindowExtWindows,
        window::{Icon, WindowBuilder},
    };
    use wry::{NewWindowResponse, PermissionKind, PermissionResponse, WebContext, WebViewBuilder};

    #[derive(Debug, Clone)]
    enum AppEvent {
        ConnectServer(String),
        ShowSetupError { current: String, error: String },
        ChangeServer,
        Quit,
    }

    fn app_config_path() -> PathBuf {
        let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
        base.join("Ralo").join("client.json")
    }

    fn webview_profile_dir() -> PathBuf {
        let base = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("."));
        base.join("Ralo").join("WebView2")
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: *mut std::ffi::c_void,
            lp_operation: *const u16,
            lp_file: *const u16,
            lp_parameters: *const u16,
            lp_directory: *const u16,
            n_show_cmd: i32,
        ) -> isize;
    }

    fn is_safe_external_url(url: &str) -> bool {
        let trimmed = url.trim();
        let lower = trimmed.to_ascii_lowercase();
        if !(lower.starts_with("https://")
            || lower.starts_with("http://")
            || lower.starts_with("mailto:"))
        {
            return false;
        }
        !trimmed.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(c, '"' | '<' | '>' | '`' | '\\' | '\0')
        })
    }

    fn open_external(url: &str) {
        if !is_safe_external_url(url) {
            return;
        }
        let op: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
        let file: Vec<u16> = url
            .trim()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: `op` and `file` are NUL-terminated UTF-16 buffers valid for the duration of the call;
        // URL has been validated by `is_safe_external_url` to allow only https/http/mailto without control/shell chars.
        unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            );
        }
    }

    fn build_windows_menu() -> Result<muda::Menu, Box<dyn std::error::Error>> {
        use muda::{Menu, MenuItem, PredefinedMenuItem, Submenu};
        let menu = Menu::new();
        let change_item = MenuItem::with_id("win-change-server", "Đổi máy chủ…", true, None);
        let quit_item = MenuItem::with_id("win-quit", "Thoát", true, None);
        let server_submenu = Submenu::with_items(
            "Ralo",
            true,
            &[
                &change_item,
                &PredefinedMenuItem::separator(),
                &quit_item,
            ],
        )
        .map_err(|e| format!("không tạo được menu Ralo: {e}"))?;
        menu.append(&server_submenu)
            .map_err(|e| format!("không gắn được submenu: {e}"))?;
        Ok(menu)
    }

    pub fn run() -> Result<(), Box<dyn std::error::Error>> {
        let cfg_path = app_config_path();
        let profile_dir = webview_profile_dir();
        let _ = std::fs::create_dir_all(&profile_dir);

        let initial_cfg = load_config(&cfg_path);
        let initial_origin = initial_cfg
            .as_ref()
            .and_then(|c| extract_origin(&c.server_url));

        let on_server_origin = Arc::new(AtomicBool::new(initial_origin.is_some()));
        let in_setup_mode = Arc::new(AtomicBool::new(initial_origin.is_none()));
        let server_origin = Arc::new(RwLock::new(initial_origin));

        let event_loop = EventLoopBuilder::<AppEvent>::with_user_event().build();
        let menu_proxy = event_loop.create_proxy();
        let ipc_proxy = event_loop.create_proxy();

        muda::MenuEvent::set_event_handler(Some(move |event: muda::MenuEvent| {
            match event.id().as_ref() {
                "win-change-server" => {
                    let _ = menu_proxy.send_event(AppEvent::ChangeServer);
                }
                "win-quit" => {
                    let _ = menu_proxy.send_event(AppEvent::Quit);
                }
                _ => {}
            }
        }));

        let mut win_builder = WindowBuilder::new()
            .with_title("Ralo")
            .with_inner_size(Size::Logical(LogicalSize::new(1280.0, 760.0)))
            .with_min_inner_size(Size::Logical(LogicalSize::new(920.0, 600.0)));

        if let Some((rgba, w, h)) = decode_png_rgba(WIN_ICON_PNG) {
            if let Ok(icon) = Icon::from_rgba(rgba, w, h) {
                win_builder = win_builder.with_window_icon(Some(icon));
            }
        }

        let window = win_builder.build(&event_loop)?;

        let win_menu = match build_windows_menu() {
            Ok(menu) => {
                if let Err(e) = unsafe { menu.init_for_hwnd(window.hwnd() as isize) } {
                    eprintln!("Ralo Windows: không gắn được menu vào cửa sổ: {e}");
                    None
                } else {
                    Some(menu)
                }
            }
            Err(e) => {
                eprintln!("Ralo Windows: không tạo được menu: {e}");
                None
            }
        };

        let mut web_ctx = WebContext::new(Some(profile_dir));
        let mut wv_builder = WebViewBuilder::new_with_web_context(&mut web_ctx)
            .with_user_agent(USER_AGENT)
            .with_autoplay(true)
            .with_clipboard(true);

        if let Some(ref cfg) = initial_cfg {
            wv_builder = wv_builder.with_url(&cfg.server_url);
        } else {
            wv_builder = wv_builder.with_html(&setup_html(None, None));
        }

        let perm_flag = Arc::clone(&on_server_origin);
        let nav_flag = Arc::clone(&on_server_origin);
        let nav_setup = Arc::clone(&in_setup_mode);
        let nav_origin = Arc::clone(&server_origin);
        let ipc_flag = Arc::clone(&on_server_origin);
        let ipc_setup = Arc::clone(&in_setup_mode);
        let ipc_origin = Arc::clone(&server_origin);
        let ipc_cfg_path = cfg_path.clone();

        let webview = wv_builder
            .with_permission_handler(move |kind| {
                let allowed = perm_flag.load(Ordering::Acquire);
                match kind {
                    PermissionKind::Camera | PermissionKind::Microphone => {
                        if allowed {
                            PermissionResponse::Allow
                        } else {
                            PermissionResponse::Deny
                        }
                    }
                    _ => PermissionResponse::Default,
                }
            })
            .with_navigation_handler(move |url| {
                let lower = url.trim().to_ascii_lowercase();
                if lower == "about:blank" || lower.starts_with("blob:") {
                    return true;
                }
                if lower.starts_with("data:") {
                    nav_flag.store(false, Ordering::Release);
                    return true;
                }
                let matches_server = nav_origin
                    .read()
                    .ok()
                    .and_then(|guard| guard.as_ref().map(|orig| is_same_origin(&url, orig)))
                    .unwrap_or(false);
                if matches_server {
                    nav_flag.store(true, Ordering::Release);
                    nav_setup.store(false, Ordering::Release);
                    return true;
                }
                open_external(&url);
                false
            })
            .with_new_window_req_handler(|url, _features| {
                open_external(&url);
                NewWindowResponse::Deny
            })
            .with_ipc_handler(move |req| {
                if !ipc_setup.load(Ordering::Acquire)
                    || ipc_flag.load(Ordering::Acquire)
                    || !is_setup_ipc_origin(&req.uri().to_string())
                {
                    return;
                }
                let Ok(val) = serde_json::from_str::<serde_json::Value>(req.body()) else {
                    return;
                };
                if val.get("type").and_then(|v| v.as_str()) != Some("save_server") {
                    return;
                }
                let raw_url = val
                    .get("url")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_owned();
                match normalize_server_url(&raw_url) {
                    Ok(normalized) => {
                        let cfg = ServerConfig {
                            server_url: normalized.clone(),
                        };
                        if let Err(e) = save_config(&ipc_cfg_path, &cfg) {
                            let _ = ipc_proxy.send_event(AppEvent::ShowSetupError {
                                current: raw_url,
                                error: format!("Không lưu được cấu hình: {e}"),
                            });
                            return;
                        }
                        if let Ok(mut guard) = ipc_origin.write() {
                            *guard = extract_origin(&normalized);
                        }
                        let _ = ipc_proxy.send_event(AppEvent::ConnectServer(normalized));
                    }
                    Err(err_msg) => {
                        let _ = ipc_proxy.send_event(AppEvent::ShowSetupError {
                            current: raw_url,
                            error: err_msg,
                        });
                    }
                }
            })
            .build(&window)?;

        let main_window_id = window.id();
        let ev_origin = Arc::clone(&server_origin);
        let ev_flag = Arc::clone(&on_server_origin);
        let ev_setup = Arc::clone(&in_setup_mode);

        event_loop.run(move |event, _target, control_flow| {
            *control_flow = ControlFlow::Wait;
            let _keep_menu = &win_menu;

            match event {
                Event::NewEvents(StartCause::Init) => {
                    window.set_visible(true);
                    window.set_focus();
                }
                Event::UserEvent(AppEvent::ConnectServer(url)) => {
                    if let Ok(mut guard) = ev_origin.write() {
                        *guard = extract_origin(&url);
                    }
                    ev_setup.store(false, Ordering::Release);
                    ev_flag.store(true, Ordering::Release);
                    let _ = webview.load_url(&url);
                }
                Event::UserEvent(AppEvent::ShowSetupError { current, error }) => {
                    ev_setup.store(true, Ordering::Release);
                    ev_flag.store(false, Ordering::Release);
                    let _ = webview.load_html(&setup_html(Some(&current), Some(&error)));
                }
                Event::UserEvent(AppEvent::ChangeServer) => {
                    ev_setup.store(true, Ordering::Release);
                    ev_flag.store(false, Ordering::Release);
                    let current = load_config(&cfg_path).map(|c| c.server_url);
                    let _ = webview.load_html(&setup_html(current.as_deref(), None));
                }
                Event::UserEvent(AppEvent::Quit) => {
                    *control_flow = ControlFlow::Exit;
                }
                Event::WindowEvent {
                    window_id,
                    event: WindowEvent::CloseRequested,
                    ..
                } if window_id == main_window_id => {
                    *control_flow = ControlFlow::Exit;
                }
                _ => {}
            }
        });
    }
}

#[cfg(target_os = "windows")]
fn main() {
    if let Err(err) = win_app::run() {
        eprintln!("Ralo Windows lỗi: {err}");
        std::process::exit(1);
    }
}

#[cfg(not(target_os = "windows"))]
fn main() {
    eprintln!("ralo-client-win chỉ chạy trên Windows (x86_64-pc-windows-*).");
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_accepts_https_and_http_and_strips_origin_slashes() {
        assert_eq!(
            normalize_server_url("https://ralo.example.com").unwrap(),
            "https://ralo.example.com"
        );
        assert_eq!(
            normalize_server_url("  HTTPS://Ralo.Example.COM///  ").unwrap(),
            "https://ralo.example.com"
        );
        assert_eq!(
            normalize_server_url("http://192.168.1.50:8080/").unwrap(),
            "http://192.168.1.50:8080"
        );
        assert_eq!(
            normalize_server_url("https://[::1]:8443/").unwrap(),
            "https://[::1]:8443"
        );
        assert_eq!(
            normalize_server_url("https://example.com/app/").unwrap(),
            "https://example.com/app"
        );
    }

    #[test]
    fn normalize_rejects_invalid_inputs() {
        assert!(normalize_server_url("").is_err());
        assert!(normalize_server_url("   ").is_err());
        assert!(normalize_server_url("ftp://example.com").is_err());
        assert!(normalize_server_url("javascript:alert(1)").is_err());
        assert!(normalize_server_url("https://user:pass@example.com").is_err());
        assert!(normalize_server_url("https://user@example.com").is_err());
        assert!(normalize_server_url("https://exa mple.com").is_err());
        assert!(normalize_server_url("https://example.com#frag").is_err());
        assert!(normalize_server_url("https://example.com:0").is_err());
        assert!(normalize_server_url("https://example.com:99999").is_err());
        assert!(normalize_server_url("https://example.com:+8080").is_err());
        assert!(validate_port("+8080").is_err());
        assert!(normalize_server_url("https://").is_err());
    }

    #[test]
    fn origin_helpers_work() {
        assert_eq!(
            extract_origin("HTTPS://Ralo.Example.com:8443/chat").as_deref(),
            Some("https://ralo.example.com:8443")
        );
        assert!(is_same_origin(
            "https://ralo.example.com/api/me",
            "https://RALO.EXAMPLE.COM"
        ));
        assert!(!is_same_origin(
            "http://ralo.example.com",
            "https://ralo.example.com"
        ));
        assert!(!is_same_origin(
            "https://evil.example.com",
            "https://ralo.example.com"
        ));
        assert!(is_cleartext_http("http://192.168.1.10:8080"));
        assert!(!is_cleartext_http("https://ralo.example.com"));
    }

    #[test]
    fn setup_ipc_origin_matches_expected_origins() {
        assert!(is_setup_ipc_origin("about:blank"));
        assert!(is_setup_ipc_origin("data:text/html;charset=utf-8,abc"));
        assert!(is_setup_ipc_origin("http://localhost/"));
        assert!(is_setup_ipc_origin("https://wry.localhost/index.html"));
        assert!(is_setup_ipc_origin("http://wry.localhost:1234"));
        assert!(!is_setup_ipc_origin("https://wry.localhost.evil.com/"));
        assert!(!is_setup_ipc_origin("https://example.com/"));
    }

    #[test]
    fn escape_html_escapes_special_chars() {
        assert_eq!(
            escape_html(r#"<a href="x" title='y'>&</a>"#),
            "&lt;a href=&quot;x&quot; title=&#39;y&#39;&gt;&amp;&lt;/a&gt;"
        );
    }

    #[test]
    fn decode_embedded_icon_png() {
        let (rgba, w, h) = decode_png_rgba(WIN_ICON_PNG).expect("valid embedded 128x128 png");
        assert_eq!((w, h), (128, 128));
        assert_eq!(rgba.len(), 128 * 128 * 4);
    }

    #[test]
    fn setup_html_renders_current_and_error() {
        let html = setup_html(Some("http://192.168.1.2:8080"), Some("Lỗi <test>"));
        assert!(html.contains("http://192.168.1.2:8080"));
        assert!(html.contains("Lỗi &lt;test&gt;"));
        assert!(html.contains("getUserMedia"));
        assert!(html.contains("Kết nối"));
    }

    #[test]
    fn config_roundtrip() {
        let dir = std::env::temp_dir().join(format!("ralo-win-test-{}", std::process::id()));
        let path = dir.join("client.json");
        let cfg = ServerConfig {
            server_url: "https://ralo.example.com".to_owned(),
        };
        save_config(&path, &cfg).unwrap();
        let loaded = load_config(&path).unwrap();
        assert_eq!(loaded, cfg);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn user_agent_contains_brand_and_version() {
        assert!(USER_AGENT.contains("RaloClient/0.2.52"));
    }
}
