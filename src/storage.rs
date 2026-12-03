//! Tự viết cho gateway: tệp tạm độc quyền cùng thư mục, quyền riêng ngay khi tạo.
use std::{fs::{self, File, OpenOptions}, io::{self, Write}, path::{Path, PathBuf}, time::{Duration, SystemTime}};
use crate::auth;

pub fn private_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)] {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    #[cfg(unix)] {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn temporary(parent: &Path) -> io::Result<(PathBuf, File)> {
    let name = auth::random_token().map_err(io::Error::other)?;
    let path = parent.join(format!(".zrs-{name}.tmp"));
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)] {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    Ok((path.clone(), options.open(path)?))
}

pub fn write_private_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let (temp, mut file) = temporary(parent)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temp, path)
    })();
    drop(file);
    if result.is_err() { let _ = fs::remove_file(temp); }
    result
}

/// Bản bất đồng bộ của `write_private_atomic`: cùng tính chất (tệp tạm độc quyền
/// 0600 cùng thư mục, ghi + sync + đổi tên nguyên tử), dùng cho đường async để
/// không chặn executor bằng I/O đồng bộ.
pub async fn write_private_atomic_async(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use tokio::io::AsyncWriteExt;
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name = auth::random_token().map_err(io::Error::other)?;
    let temp = parent.join(format!(".zrs-{name}.tmp"));
    let mut options = tokio::fs::OpenOptions::new();
    options.create_new(true).write(true);
    // `mode` là phương thức sẵn có của tokio::fs::OpenOptions trên Unix.
    #[cfg(unix)] {
        options.mode(0o600);
    }
    let mut file = options.open(&temp).await?;
    let result = async {
        file.write_all(bytes).await?;
        file.sync_all().await?;
        tokio::fs::rename(&temp, path).await
    }
    .await;
    drop(file);
    if result.is_err() {
        let _ = tokio::fs::remove_file(&temp).await;
    }
    result
}

/// Tệp tạm `.zrs-*.tmp` của `write_private_atomic` sót lại (tiến trình chết giữa ghi/đổi tên) quá hạn này thì dọn.
pub const STALE_TMP: Duration = Duration::from_secs(3600);

/// Xóa tệp tạm `.zrs-*.tmp` trong `dir` cũ hơn `max_age` (chỉ tệp thường, không đệ quy). Trả số tệp đã xóa; lỗi bị bỏ qua (dọn nền).
pub fn remove_stale_tmp(dir: &Path, max_age: Duration) -> usize {
    let now = SystemTime::now();
    let mut removed = 0usize;
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !(name.starts_with(".zrs-") && name.ends_with(".tmp")) { continue; }
        let Ok(meta) = fs::symlink_metadata(entry.path()) else { continue };
        let age = now.duration_since(meta.modified().unwrap_or(now)).unwrap_or_default();
        if meta.is_file() && age > max_age && fs::remove_file(entry.path()).is_ok() { removed += 1; }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Fixture;

    /// Tệp tạm sót quá hạn bị dọn; tệp tạm mới và tệp thường không bị đụng.
    #[test]
    fn stale_tmp_files_are_removed_but_fresh_and_regular_files_stay() {
        let root = Fixture::new();
        let old = root.0.join(".zrs-old.tmp");
        let fresh = root.0.join(".zrs-fresh.tmp");
        let regular = root.0.join("session.json");
        for p in [&old, &fresh, &regular] { fs::write(p, b"x").unwrap(); }
        File::options().write(true).open(&old).unwrap().set_modified(SystemTime::now() - Duration::from_secs(7200)).unwrap();
        File::options().write(true).open(&regular).unwrap().set_modified(SystemTime::now() - Duration::from_secs(7200)).unwrap();
        assert_eq!(remove_stale_tmp(&root.0, STALE_TMP), 1);
        assert!(!old.exists() && fresh.exists() && regular.exists());
        assert_eq!(remove_stale_tmp(&root.0.join("khong-co"), STALE_TMP), 0, "thư mục không tồn tại: không lỗi");
    }

    #[test]
    fn permissions_at_creation_and_failed_replace() {
        let root = Fixture::new();
        let (path, file) = temporary(&root.0).unwrap();
        #[cfg(unix)] {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(fs::metadata(&root.0).unwrap().permissions().mode() & 0o777, 0o700);
        }
        drop(file);
        fs::remove_file(path).unwrap();
        let target = root.0.join("app_sessions.json");
        write_private_atomic(&target, b"old fake session").unwrap();
        #[cfg(unix)] {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let blocked = root.0.join("blocked");
        fs::create_dir(&blocked).unwrap();
        fs::write(blocked.join("old"), b"preserved").unwrap();
        assert!(write_private_atomic(&blocked, b"new").is_err());
        assert_eq!(fs::read(blocked.join("old")).unwrap(), b"preserved");
        assert!(write_private_atomic(&root.0.join("missing/session"), b"new").is_err());
        assert_eq!(fs::read(&target).unwrap(), b"old fake session");
        assert_eq!(fs::read_dir(&root.0).unwrap().count(), 2);
    }

    #[test]
    fn readers_only_observe_complete_replacements() {
        let root = Fixture::new();
        let target = root.0.join("session");
        let first = vec![b'a'; 8192];
        let second = vec![b'b'; 16384];
        write_private_atomic(&target, &first).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for _ in 0..100 {
                    write_private_atomic(&target, &second).unwrap();
                    write_private_atomic(&target, &first).unwrap();
                }
            });
            for _ in 0..1000 {
                let bytes = fs::read(&target).unwrap();
                assert!(bytes == first || bytes == second);
            }
        });
    }

    #[tokio::test]
    async fn async_atomic_write_keeps_permissions_and_failed_replace() {
        let root = Fixture::new();
        let target = root.0.join("async_session");
        write_private_atomic_async(&target, b"old fake session").await.unwrap();
        #[cfg(unix)] {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert_eq!(fs::read(&target).unwrap(), b"old fake session");
        write_private_atomic_async(&target, b"new fake session").await.unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new fake session");
        let blocked = root.0.join("blocked");
        fs::create_dir(&blocked).unwrap();
        fs::write(blocked.join("old"), b"preserved").unwrap();
        assert!(write_private_atomic_async(&blocked, b"new").await.is_err());
        assert_eq!(fs::read(blocked.join("old")).unwrap(), b"preserved");
        assert!(write_private_atomic_async(&root.0.join("missing/session"), b"new").await.is_err());
        assert_eq!(fs::read(&target).unwrap(), b"new fake session");
    }
}
