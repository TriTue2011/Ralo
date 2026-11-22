#[tokio::main]
async fn main() -> std::process::ExitCode {
    if std::env::args().skip(1).collect::<Vec<_>>() != ["serve"] {
        eprintln!("Cách dùng: zalo-rs serve");
        return std::process::ExitCode::from(64);
    }
    match zalo_rs::serve().await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Không khởi động được máy chủ HTTP: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
