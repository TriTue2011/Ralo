use std::process::Command;

#[test]
fn missing_credentials_refuse_process_start_without_disclosing_values() {
    for variables in [vec![], vec![("ZALO_PC_APP_USER", "fake-user-not-to-print")],
        vec![("ZALO_PC_APP_USER","fake-user-not-to-print"),("ZALO_PC_APP_PASSWORD_HASH","fake-hash-not-to-print")]] {
        let result = Command::new(env!("CARGO_BIN_EXE_zalo-rs")).arg("serve")
            .env_clear().envs(variables).output().unwrap();
        assert!(!result.status.success());
        let stderr = String::from_utf8(result.stderr).unwrap();
        assert!(stderr.contains("Không khởi động được máy chủ HTTP"));
        assert!(stderr.contains("ZALO_PC_APP_"));
        assert!(!stderr.contains("fake-user-not-to-print"));
        assert!(!stderr.contains("fake-hash-not-to-print"));
    }
}

/// SIGTERM (docker stop) phải dừng máy chủ êm và thoát mã 0 trong vài giây; trước đây tiến trình bị tín hiệu giết thẳng (không có mã thoát).
#[test]
fn sigterm_stops_the_server_gracefully_with_exit_code_zero() {
    use std::{io::{Read, Write}, net::{TcpListener, TcpStream}, time::{Duration, Instant}};
    let data_dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("sigterm-{}", std::process::id()));
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut child = Command::new(env!("CARGO_BIN_EXE_zalo-rs")).arg("serve").env_clear()
        .env("ZALO_PC_APP_USER", "nguoi-thu").env("ZALO_PC_APP_PASSWORD", "mat-khau-gia-de-thu")
        .env("ZALO_PC_DATA_DIR", &data_dir).env("ZALO_PC_HOST", "127.0.0.1").env("ZALO_PC_PORT", port.to_string())
        .env("ZALO_PC_HTTPS", "0").env("ZALO_PC_WS", "0")
        .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
    let outcome = (|| -> Result<Option<i32>, String> {
        let up_deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = child.try_wait().map_err(|e| e.to_string())? { return Err(format!("máy chủ thoát sớm: {status:?}")); }
            if let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) {
                stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
                let _ = stream.write_all(b"GET /api/app/status HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
                let mut reply = String::new();
                let _ = stream.read_to_string(&mut reply);
                if reply.starts_with("HTTP/1.1 200") { break; }
            }
            if Instant::now() > up_deadline { return Err("máy chủ không lên trong 30 giây".into()); }
            std::thread::sleep(Duration::from_millis(100));
        }
        let kill = Command::new("kill").arg("-TERM").arg(child.id().to_string()).status().map_err(|e| e.to_string())?;
        if !kill.success() { return Err("kill -TERM thất bại".into()); }
        let stop_deadline = Instant::now() + Duration::from_secs(8);
        loop {
            if let Some(status) = child.try_wait().map_err(|e| e.to_string())? { return Ok(status.code()); }
            if Instant::now() > stop_deadline { return Err("máy chủ không thoát trong 8 giây sau SIGTERM".into()); }
            std::thread::sleep(Duration::from_millis(50));
        }
    })();
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&data_dir);
    assert_eq!(outcome, Ok(Some(0)), "SIGTERM phải làm máy chủ thoát với mã 0");
}
