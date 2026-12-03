//! Đường dẫn của một fd đang mở — MỘT chỗ duy nhất biết `/proc/self/fd` (Linux) và `fcntl(F_GETPATH)` (macOS, không có `/proc`).
//! Dùng cho kho tệp nhận về (`zalo::file_inbox`), thăm dò video (`zalo::file_probe`) và nguồn video cuộc gọi (`calls::source`).
use std::{io, os::fd::RawFd, path::{Path, PathBuf}};

/// Đường dẫn thật hiện tại của tệp/thư mục mà `fd` đang trỏ tới (Linux: đọc liên kết `/proc/self/fd/N`).
#[cfg(not(target_os = "macos"))]
pub(crate) fn of_fd(fd: RawFd) -> io::Result<PathBuf> {
    std::fs::read_link(format!("/proc/self/fd/{fd}"))
}

/// macOS: `fcntl(fd, F_GETPATH, buf)` (sys/fcntl.h: F_GETPATH = 50, buf dài PATH_MAX = 1024) trả đường dẫn thật của fd.
/// Khai báo `fcntl` trực tiếp (như `store.rs` làm với `malloc_trim`) để khỏi thêm crate `libc` — build chạy `--locked`.
#[cfg(target_os = "macos")]
pub(crate) fn of_fd(fd: RawFd) -> io::Result<PathBuf> {
    use std::{ffi::{CStr, OsStr, c_char, c_int}, os::unix::ffi::OsStrExt};
    unsafe extern "C" {
        fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    }
    const F_GETPATH: c_int = 50;
    const PATH_MAX: usize = 1024;
    let mut buf = [0 as c_char; PATH_MAX];
    // SAFETY: F_GETPATH ghi tối đa PATH_MAX byte (kể cả NUL) vào `buf`, đúng kích thước mảng; `fd` do người gọi giữ mở.
    if unsafe { fcntl(fd, F_GETPATH, buf.as_mut_ptr()) } == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: khi thành công, `buf` chứa chuỗi kết thúc bằng NUL.
    let bytes = unsafe { CStr::from_ptr(buf.as_ptr()) }.to_bytes();
    Ok(PathBuf::from(OsStr::from_bytes(bytes)))
}

/// Đường dẫn để ffmpeg/ffprobe mở lại đúng tệp đã nạp sẵn làm stdin (fd 0). Linux: `/proc/self/fd/0` mở LẠI tệp (offset mới).
/// macOS: `/dev/fd/0` là `dup` của fd 0 nên CHIA SẺ offset — người gọi phải tua về 0 trước mỗi lần chạy (xem `rewind`).
pub(crate) const STDIN_FILE: &str = if cfg!(target_os = "macos") { "/dev/fd/0" } else { "/proc/self/fd/0" };

/// Đường dẫn gốc để nối tên tệp con của một thư mục đã mở. Linux: `/proc/self/fd/N` (ghim đúng inode đã kiểm, kể cả khi đường
/// dẫn bị đổi sau đó). macOS: `/dev/fd/N/<tên>` không duyệt được nên dùng đường dẫn chuẩn; mọi lần mở tệp con đều kiểm lại
/// bằng `of_fd` + (dev, ino) sau khi mở (xem `file_inbox::CacheDir::open_file`).
pub(crate) fn dir_base(dir_fd: RawFd, canonical: &Path) -> PathBuf {
    if cfg!(target_os = "macos") { canonical.to_path_buf() } else { PathBuf::from(format!("/proc/self/fd/{dir_fd}")) }
}

/// Tua tệp về đầu trước khi giao cho tiến trình con làm stdin (offset được chia sẻ giữa các bản `try_clone`).
pub(crate) fn rewind(file: &mut std::fs::File) -> io::Result<()> {
    use std::io::Seek;
    file.seek(io::SeekFrom::Start(0)).map(|_| ())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;

    #[test]
    fn of_fd_returns_the_real_path_of_an_open_file_and_directory() {
        let root = crate::test_support::Fixture::new();
        let dir = root.0.canonicalize().unwrap();
        let path = dir.join("x.bin");
        std::fs::write(&path, b"abc").unwrap();
        let file = std::fs::File::open(&path).unwrap();
        assert_eq!(of_fd(file.as_raw_fd()).unwrap(), path);
        let handle = std::fs::File::open(&dir).unwrap();
        assert_eq!(of_fd(handle.as_raw_fd()).unwrap(), dir);
        // Đổi tên tệp khi đang mở: of_fd phải theo tệp, không theo tên cũ.
        let moved = dir.join("y.bin");
        std::fs::rename(&path, &moved).unwrap();
        assert_eq!(of_fd(file.as_raw_fd()).unwrap(), moved);
        assert!(of_fd(-1).is_err());
    }

    #[test]
    fn rewind_resets_the_offset_shared_by_clones() {
        use std::io::Read;
        let root = crate::test_support::Fixture::new();
        let path = root.0.join("r.bin");
        std::fs::write(&path, b"0123456789").unwrap();
        let mut first = std::fs::File::open(&path).unwrap();
        let mut second = first.try_clone().unwrap();
        let mut buf = [0u8; 4];
        first.read_exact(&mut buf).unwrap();
        rewind(&mut second).unwrap();
        let mut again = [0u8; 4];
        first.read_exact(&mut again).unwrap();
        assert_eq!(&again, b"0123");
    }
}
