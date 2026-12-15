use std::{path::PathBuf, sync::atomic::{AtomicU64, Ordering}};
use crate::{config::Config, storage};

pub struct Fixture(pub PathBuf);
impl Fixture {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = PathBuf::from(format!("target/m0-tests/{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        storage::private_dir(&path).unwrap();
        Self(path)
    }
    pub fn config(&self, extra: &[(&str, &str)]) -> Result<Config, &'static str> {
        Config::from_values(|key| {
            if let Some((_, value)) = extra.iter().find(|(k, _)| *k == key) { return Some((*value).into()); }
            match key {
                "ZALO_PC_APP_USER" => Some("nguoi-thu".into()),
                "ZALO_PC_APP_PASSWORD" => Some("mat-khau-gia-de-thu".into()),
                "ZALO_PC_DATA_DIR" => Some(self.0.to_str().unwrap().into()),
                "ZALO_PC_CONTACTS_WARM_DELAY_MS" => Some("60000".into()),
                "ZALO_PC_MOBILE_AUTO_RECONCILE" => Some("0".into()),
                _ => None,
            }
        })
    }
}
impl Drop for Fixture {
    // Tác vụ nền của test có thể còn ghi vào thư mục lúc xóa (DirectoryNotEmpty): thử lại vài lần; thư mục tạm còn sót không làm hỏng phép kiểm.
    fn drop(&mut self) {
        for _ in 0..10 {
            match std::fs::remove_dir_all(&self.0) { Ok(()) => return, Err(e) if e.kind() == std::io::ErrorKind::NotFound => return, Err(_) => std::thread::sleep(std::time::Duration::from_millis(50)) }
        }
    }
}

pub struct FakeZalo {
    pub addr: std::net::SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

impl FakeZalo {
    pub async fn spawn(router: axum::Router) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap(); });
        Self { addr, task }
    }
}

impl Drop for FakeZalo {
    fn drop(&mut self) { self.task.abort(); }
}
