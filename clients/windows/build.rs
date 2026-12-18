// Nhúng assets/app.ico làm biểu tượng của tệp .exe (Windows). Nơi khác không làm gì.
fn main() {
    println!("cargo:rerun-if-changed=assets/app.ico");
    #[cfg(windows)]
    {
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
            let mut res = winresource::WindowsResource::new();
            res.set_icon("assets/app.ico");
            res.compile().expect("không nhúng được biểu tượng vào .exe");
        }
    }
}
