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
