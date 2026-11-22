//! Tự viết cho gateway: tệp tạm độc quyền cùng thư mục, quyền riêng ngay khi tạo.
use std::{fs::{self, File, OpenOptions}, io::{self, Write}, path::{Path, PathBuf}};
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Fixture;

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
}
