//! Ứng dụng Zalo macOS (.app) — Single process: embedded axum server + native WKWebView qua wry/tao.
//!
//! Chỉ biên dịch và chạy trên macOS khi bật feature `macos-app`.

#[cfg(any(target_os = "macos", test))]
use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    run_macos_app()
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("Nhị phân zalo-rs-macos chỉ hỗ trợ hệ điều hành macOS.");
    std::process::exit(1);
}

#[cfg(any(target_os = "macos", test))]
fn starts_with_ignore_ascii_case(s: &str, prefix: &str) -> bool {
    s.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

#[cfg(any(target_os = "macos", test))]
fn is_local_origin(url: &str, local_port: u16) -> bool {
    let origin = format!("http://127.0.0.1:{local_port}");
    let Some(head) = url.get(..origin.len()) else {
        return false;
    };
    let rest = &url[origin.len()..];
    head.eq_ignore_ascii_case(&origin)
        && (rest.is_empty()
            || rest.starts_with('/')
            || rest.starts_with('?')
            || rest.starts_with('#'))
}

#[cfg(any(target_os = "macos", test))]
fn is_allowed_webview_url(url: &str, local_port: u16) -> bool {
    let trimmed = url.trim();
    trimmed.eq_ignore_ascii_case("about:blank")
        || starts_with_ignore_ascii_case(trimmed, "blob:")
        || starts_with_ignore_ascii_case(trimmed, "data:")
        || is_local_origin(trimmed, local_port)
}

#[cfg(any(target_os = "macos", test))]
fn is_external_openable_url(url: &str, local_port: u16) -> bool {
    let trimmed = url.trim();
    if is_local_origin(trimmed, local_port) {
        return false;
    }
    starts_with_ignore_ascii_case(trimmed, "https://")
        || starts_with_ignore_ascii_case(trimmed, "http://")
        || starts_with_ignore_ascii_case(trimmed, "mailto:")
}

#[cfg(any(target_os = "macos", test))]
fn is_downloadable_url(url: &str, local_port: u16) -> bool {
    let trimmed = url.trim();
    is_local_origin(trimmed, local_port)
        || starts_with_ignore_ascii_case(trimmed, "blob:")
        || starts_with_ignore_ascii_case(trimmed, "https://")
        || starts_with_ignore_ascii_case(trimmed, "http://")
}

#[cfg(any(target_os = "macos", test))]
fn unique_download_path(dir: &Path, filename: &str) -> PathBuf {
    let base = Path::new(filename)
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::trim)
        .unwrap_or("");
    let sanitized = if base.is_empty()
        || base == "."
        || base == ".."
        || base.contains('/')
        || base.contains('\\')
        || base.contains('\0')
    {
        "ralo-download"
    } else {
        base
    };

    let candidate = dir.join(sanitized);
    if !candidate.exists() {
        return candidate;
    }

    let sanitized_path = Path::new(sanitized);
    let stem = sanitized_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("ralo-download");
    let ext = sanitized_path
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty());

    let mut counter: usize = 1;
    loop {
        let next_name = match ext {
            Some(ext) => format!("{stem} ({counter}).{ext}"),
            None => format!("{stem} ({counter})"),
        };
        let next_path = dir.join(next_name);
        if !next_path.exists() {
            return next_path;
        }
        counter += 1;
    }
}

#[cfg(any(target_os = "macos", test))]
fn resolve_download_path(downloads_dir: &Path, suggested: &Path) -> PathBuf {
    let filename = suggested
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("ralo-download");
    unique_download_path(downloads_dir, filename)
}

#[cfg(target_os = "macos")]
fn run_macos_app() -> Result<(), Box<dyn std::error::Error>> {
    use std::net::SocketAddr;
    use tao::{
        dpi::{LogicalSize, Size},
        event::{Event, StartCause, WindowEvent},
        event_loop::{ControlFlow, EventLoop},
        window::WindowBuilder,
    };
    use wry::WebViewBuilder;

    // 1. Xác định thư mục dữ liệu chuẩn macOS: ~/Library/Application Support/zalo-rs
    let data_dir = match std::env::var("ZALO_PC_DATA_DIR") {
        Ok(dir) if !dir.trim().is_empty() => PathBuf::from(dir.trim()),
        _ => {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
            PathBuf::from(home).join("Library").join("Application Support").join("zalo-rs")
        }
    };
    std::fs::create_dir_all(&data_dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&data_dir, std::fs::Permissions::from_mode(0o700));
    }

    // 2. Sinh khóa phiên ngẫu nhiên (32 bytes hex) trao trực tiếp cho webview
    let mut random_bytes = [0u8; 32];
    getrandom::fill(&mut random_bytes).map_err(|e| format!("Không lấy được entropy: {e}"))?;
    let personal_token = random_bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();

    // 3. Khởi tạo runtime Tokio nền cho máy chủ Axum
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    // 4. Mở listener trên loopback cổng tự do 127.0.0.1:0
    let requested_port = std::env::var("ZALO_PC_PORT").ok().and_then(|p| p.parse::<u16>().ok()).unwrap_or(0);
    let (actual_port, server_handle) = runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", requested_port)).await?;
        let addr = listener.local_addr()?;
        let port = addr.port();

        let data_dir_str = data_dir.to_str().unwrap_or("./data").to_owned();
        let personal_tok_clone = personal_token.clone();

        let config = zalo_rs::config::Config::from_values(move |key| match key {
            "ZALO_PC_PERSONAL_MODE" => Some("1".into()),
            "ZALO_PC_PERSONAL_TOKEN" => Some(personal_tok_clone.clone()),
            "ZALO_PC_HOST" => Some("127.0.0.1".into()),
            "ZALO_PC_PORT" => Some(port.to_string()),
            "ZALO_PC_DATA_DIR" => Some(data_dir_str.clone()),
            "ZALO_PC_UI" => Some("1".into()),
            "ZALO_PC_DESKTOP" => Some("macos".into()),
            "ZALO_PC_NATIVE_APP" => Some("1".into()),
            _ => std::env::var(key).ok(),
        }).map_err(std::io::Error::other)?;

        let app = zalo_rs::router(config);
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await;
        });

        Ok::<_, Box<dyn std::error::Error>>((port, handle))
    })?;

    // 5. Khởi tạo Event Loop của Tao và cửa sổ chính
    let event_loop = EventLoop::new();
    let window = WindowBuilder::new()
        .with_title("Ralo")
        .with_inner_size(Size::Logical(LogicalSize::new(1280.0, 760.0)))
        .with_min_inner_size(Size::Logical(LogicalSize::new(920.0, 600.0)))
        .build(&event_loop)?;

    // 6. Khởi tạo Wry WebView trỏ vào loopback kèm token phiên
    let start_url = format!("http://127.0.0.1:{actual_port}/?token={personal_token}");
    let webview = WebViewBuilder::new()
        .with_url(&start_url)
        .with_devtools(cfg!(debug_assertions))
        .with_autoplay(true)
        .with_clipboard(true)
        .with_navigation_handler(move |url| {
            if is_allowed_webview_url(&url, actual_port) {
                true
            } else {
                if is_external_openable_url(&url, actual_port) {
                    let _ = std::process::Command::new("/usr/bin/open")
                        .arg("--")
                        .arg(&url)
                        .spawn();
                }
                false
            }
        })
        .with_new_window_req_handler(move |url| {
            if is_external_openable_url(&url, actual_port) {
                let _ = std::process::Command::new("/usr/bin/open")
                    .arg("--")
                    .arg(&url)
                    .spawn();
            }
            false
        })
        .with_download_started_handler(move |url, path| {
            if !is_downloadable_url(&url, actual_port) {
                return false;
            }
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
            let downloads_dir = PathBuf::from(home).join("Downloads");
            let _ = std::fs::create_dir_all(&downloads_dir);
            *path = resolve_download_path(&downloads_dir, path);
            true
        })
        .build(&window)?;

    // 7. Vòng lặp sự kiện: Đóng cửa sổ = Ẩn xuống nền; Bấm Dock/Reopen = Hiện lại
    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::NewEvents(StartCause::Init) => {
                // Đảm bảo cửa sổ hiển thị và có focus khi bắt đầu
                window.set_visible(true);
                window.set_focus();
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                // YÊU CẦU CỐT LÕI: Đóng cửa sổ mà chưa thoát thì vẫn nhận tin
                // Không dừng tiến trình, chỉ ẩn cửa sổ
                window.set_visible(false);
            }
            Event::Reopen { .. } => {
                // Khi người dùng bấm lại vào icon Zalo trên Dock
                window.set_visible(true);
                window.set_focus();
            }
            Event::LoopDestroyed => {
                server_handle.abort();
            }
            _ => {
                let _ = &webview;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "zalo-rs-macos-test-{label}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create temp test dir");
            Self(dir)
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn allowed_webview_url_accepts_local_and_internal_schemes_only() {
        assert!(is_allowed_webview_url("about:blank", 4123));
        assert!(is_allowed_webview_url("ABOUT:BLANK", 4123));
        assert!(is_allowed_webview_url("blob:http://127.0.0.1:4123/abc", 4123));
        assert!(is_allowed_webview_url("data:image/png;base64,AAAA", 4123));
        assert!(is_allowed_webview_url("http://127.0.0.1:4123", 4123));
        assert!(is_allowed_webview_url("http://127.0.0.1:4123/?token=secret", 4123));
        assert!(is_allowed_webview_url("http://127.0.0.1:4123#frag", 4123));

        assert!(!is_allowed_webview_url("http://127.0.0.1:41230/", 4123));
        assert!(!is_allowed_webview_url("http://127.0.0.1:9999/", 4123));
        assert!(!is_allowed_webview_url("https://example.com", 4123));
        assert!(!is_allowed_webview_url("javascript:alert(1)", 4123));
        assert!(!is_allowed_webview_url("file:///etc/passwd", 4123));
        assert!(!is_allowed_webview_url("smb://nas/share", 4123));
        assert!(!is_allowed_webview_url("ssh://host", 4123));
    }

    #[test]
    fn external_openable_url_allows_safe_external_and_rejects_local_or_unsafe() {
        assert!(is_external_openable_url("https://zalo.me", 4123));
        assert!(is_external_openable_url("HTTPS://example.com/a?b=1", 4123));
        assert!(is_external_openable_url("mailto:user@example.com", 4123));
        assert!(is_external_openable_url("MAILTO:user@example.com", 4123));
        assert!(is_external_openable_url("http://example.com/page", 4123));

        assert!(!is_external_openable_url("http://127.0.0.1:4123", 4123));
        assert!(!is_external_openable_url("http://127.0.0.1:4123/?token=secret", 4123));
        assert!(!is_external_openable_url("javascript:alert(1)", 4123));
        assert!(!is_external_openable_url("file:///etc/passwd", 4123));
        assert!(!is_external_openable_url("data:text/html,hi", 4123));
        assert!(!is_external_openable_url("smb://nas/share", 4123));
        assert!(!is_external_openable_url("ssh://user@host", 4123));
        assert!(!is_external_openable_url("about:blank", 4123));
        assert!(!is_external_openable_url("blob:https://example.com/1", 4123));
    }

    #[test]
    fn downloadable_url_accepts_expected_schemes_and_rejects_unsafe() {
        assert!(is_downloadable_url("http://127.0.0.1:4123/api/media/1", 4123));
        assert!(is_downloadable_url("blob:http://127.0.0.1:4123/123", 4123));
        assert!(is_downloadable_url("https://cdn.example.com/file.pdf", 4123));
        assert!(is_downloadable_url("http://example.com/file.zip", 4123));

        assert!(!is_downloadable_url("javascript:alert(1)", 4123));
        assert!(!is_downloadable_url("file:///etc/passwd", 4123));
        assert!(!is_downloadable_url("data:text/plain,abc", 4123));
        assert!(!is_downloadable_url("smb://nas/file", 4123));
        assert!(!is_downloadable_url("ssh://host/file", 4123));
    }

    #[test]
    fn unique_and_resolve_download_path_sanitize_and_avoid_clobbering() {
        let guard = TempDirGuard::new("downloads");
        let dir = &guard.0;

        let first = unique_download_path(dir, "photo.png");
        assert_eq!(first, dir.join("photo.png"));
        std::fs::write(&first, b"1").expect("write first");

        let second = unique_download_path(dir, "photo.png");
        assert_eq!(second, dir.join("photo (1).png"));
        std::fs::write(&second, b"2").expect("write second");

        let third = unique_download_path(dir, "photo.png");
        assert_eq!(third, dir.join("photo (2).png"));

        let readme = unique_download_path(dir, "README");
        assert_eq!(readme, dir.join("README"));
        std::fs::write(&readme, b"r").expect("write readme");
        assert_eq!(unique_download_path(dir, "README"), dir.join("README (1)"));

        assert_eq!(unique_download_path(dir, ""), dir.join("ralo-download"));
        assert_eq!(unique_download_path(dir, "."), dir.join("ralo-download"));
        assert_eq!(unique_download_path(dir, ".."), dir.join("ralo-download"));
        assert_eq!(unique_download_path(dir, "foo\\bar.png"), dir.join("ralo-download"));
        assert_eq!(unique_download_path(dir, "../../secret.txt"), dir.join("secret.txt"));

        assert_eq!(
            resolve_download_path(dir, Path::new("/Users/test/tmp/report.pdf")),
            dir.join("report.pdf")
        );
        assert_eq!(
            resolve_download_path(dir, Path::new("/Users/test/tmp/photo.png")),
            dir.join("photo (2).png")
        );
        assert_eq!(
            resolve_download_path(dir, Path::new("..")),
            dir.join("ralo-download")
        );
    }
}
