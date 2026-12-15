//! Biên HTTP và đăng nhập QR Zalo của gateway.
#![recursion_limit = "256"]   // json!{…} bộ đếm media nhiều trường (udp.rs snapshot) vượt mặc định 128 sau khi gộp hai nhánh
pub mod auth;
pub mod config;
pub mod proxy;
pub mod rest;
mod tls_serve;
mod storage;
mod fd_path;
mod bounded_cache;
mod accounts;
pub mod mobile;
pub mod zalo;
#[cfg(test)]
mod test_support;
pub use rest::router;

pub async fn serve() -> Result<(), Box<dyn std::error::Error>> {
    let config = config::Config::from_env().map_err(std::io::Error::other)?;
    let listener = tokio::net::TcpListener::bind((config.host.as_str(), config.port))
        .await.map_err(|_| std::io::Error::other("Không mở được địa chỉ HTTP đã cấu hình."))?;
    let data_dir = config.data_dir.clone();
    let app = router(config);
    if tls_serve::enabled() {
        let addr = listener.local_addr()?;
        match tls_serve::acceptor(&data_dir.join("tls"), addr) {
            Ok(acceptor) => {
                eprintln!("zalo-rs: nghe http://{addr} và https://{addr} (cùng cổng, chứng chỉ tự ký)");
                return tls_serve::serve_dual(listener, app, acceptor, shutdown_signal()).await.map_err(std::io::Error::other).map_err(Into::into);
            }
            Err(e) => eprintln!("zalo-rs: HTTPS tắt vì không dựng được chứng chỉ ({e}); vẫn nghe HTTP"),
        }
    }
    tls_serve::serve_plain(listener, app, shutdown_signal()).await.map_err(std::io::Error::other)?;
    Ok(())
}

/// Hoàn tất khi nhận SIGTERM (`docker stop`, systemd) hoặc SIGINT (Ctrl-C). Không cài được bộ lắng nghe tín hiệu thì không bao giờ hoàn tất
/// (giữ hành vi cũ: tín hiệu giết thẳng tiến trình) thay vì dừng máy chủ ngay.
async fn shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let (Ok(mut term), Ok(mut int)) = (signal(SignalKind::terminate()), signal(SignalKind::interrupt())) else {
        return std::future::pending().await;
    };
    tokio::select! { _ = term.recv() => {}, _ = int.recv() => {} }
    eprintln!("zalo-rs: nhận tín hiệu dừng, đóng kết nối êm rồi thoát");
}
pub mod store;
pub mod system_events;
pub mod wallpaper;
pub mod theme_sync;
pub mod events;
pub mod ingress;
pub mod ha_ingress;
pub mod webhooks;
pub mod net_guard;
pub mod ai;
pub mod receive;
pub mod calls;
pub mod backup;

pub mod auto_delete;
pub mod drive_backup;
