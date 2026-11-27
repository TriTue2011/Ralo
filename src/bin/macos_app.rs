//! Ứng dụng Zalo macOS (.app) — Single process: embedded axum server + native WKWebView qua wry/tao.
//!
//! Chỉ biên dịch và chạy trên macOS khi bật feature `macos-app`.

#[cfg(target_os = "macos")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    run_macos_app()
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("Nhị phân zalo-rs-macos chỉ hỗ trợ hệ điều hành macOS.");
    std::process::exit(1);
}

#[cfg(target_os = "macos")]
fn run_macos_app() -> Result<(), Box<dyn std::error::Error>> {
    use std::{net::SocketAddr, path::PathBuf, sync::Arc};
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
        .with_title("Zalo")
        .with_inner_size(Size::Logical(LogicalSize::new(1024.0, 720.0)))
        .with_min_inner_size(Size::Logical(LogicalSize::new(800.0, 600.0)))
        .build(&event_loop)?;

    // 6. Khởi tạo Wry WebView trỏ vào loopback kèm token phiên
    let start_url = format!("http://127.0.0.1:{actual_port}/?token={personal_token}");
    let webview = WebViewBuilder::new()
        .with_url(&start_url)
        .with_devtools(cfg!(debug_assertions))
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
