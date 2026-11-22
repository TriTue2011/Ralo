//! Biên HTTP và đăng nhập QR Zalo của gateway.
pub mod auth;
pub mod config;
pub mod proxy;
pub mod rest;
mod storage;
mod accounts;
pub mod zalo;
#[cfg(test)]
mod test_support;
pub use rest::router;

pub async fn serve() -> Result<(), Box<dyn std::error::Error>> {
    let config = config::Config::from_env().map_err(std::io::Error::other)?;
    let listener = tokio::net::TcpListener::bind((config.host.as_str(), config.port))
        .await.map_err(|_| std::io::Error::other("Không mở được địa chỉ HTTP đã cấu hình."))?;
    axum::serve(listener, router(config).into_make_service_with_connect_info::<std::net::SocketAddr>()).await?;
    Ok(())
}
pub mod store;
pub mod events;
pub mod ingress;
pub mod webhooks;
pub mod receive;
pub mod calls;
