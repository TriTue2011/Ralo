use std::{ffi::OsStr, fs::File, process::Stdio, time::Duration};

use serde_json::{Value, json};
use tokio::{io::AsyncReadExt, process::Command};

pub(crate) const IMAGE_THUMB_MAX_EDGE: u32 = 480;
const IMAGE_THUMB_MAX_BYTES: usize = 512 * 1024;
const IMAGE_THUMB_TIMEOUT: Duration = Duration::from_secs(15);

async fn run(binary: &OsStr, file: File, args: &[&str], limit: usize) -> Option<Vec<u8>> {
    run_within(binary, file, args, limit, Duration::from_secs(30)).await
}

/// Hết giờ phải kill + wait tiến trình (không chỉ để `kill_on_drop` lo): trước đây `.await.ok()?` bỏ child ra khỏi phạm vi mà không thu hồi.
async fn run_within(binary: &OsStr, file: File, args: &[&str], limit: usize, within: Duration) -> Option<Vec<u8>> {
    let mut child = Command::new(binary).args(args).stdin(Stdio::from(file)).stdout(Stdio::piped())
        .stderr(Stdio::null()).kill_on_drop(true).spawn().ok()?;
    let stdout = child.stdout.take()?.take(limit as u64 + 1);
    let outcome = tokio::time::timeout(within, async {
        let mut data = Vec::new();
        let read_fut = async {
            let mut stdout = stdout;
            let res = stdout.read_to_end(&mut data).await;
            drop(stdout);
            res
        };
        let (read, status) = tokio::join!(read_fut, child.wait());
        read.ok()?;
        (status.ok()?.success() && data.len() <= limit).then_some(data)
    }).await;
    match outcome {
        Ok(result) => result,
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            None
        }
    }
}

// An unlinked regular file is inherited as stdin; the input path and allowed
// demuxers are fixed, so media playlists cannot open caller-supplied paths/URLs.
pub(crate) async fn probe(mut file: File) -> (Value, Option<Vec<u8>>) {
    let Some(probe_file) = file.try_clone().ok() else { return (json!({}), None); };
    let data = run(&crate::calls::video::ffprobe_bin(), probe_file, &["-v","error","-protocol_whitelist","file,pipe", "-format_whitelist","mov,matroska,webm",
        "-select_streams","v:0","-show_streams","-show_format","-of","json",crate::fd_path::STDIN_FILE],64*1024).await;
    let parsed = data.and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok()).unwrap_or(json!({}));
    let stream = &parsed["streams"][0];
    let number = |value: &Value| value.as_f64().or_else(|| value.as_str()?.parse::<f64>().ok()).filter(|value| value.is_finite()).unwrap_or(0.0);
    let (mut width, mut height) = (number(&stream["width"]) as u64, number(&stream["height"]) as u64);
    let mut rotation = number(&stream["tags"]["rotate"]) as i64;
    for entry in stream["side_data_list"].as_array().into_iter().flatten() {
        if let Some(value) = entry.get("rotation") { rotation = number(value) as i64; }
    }
    if rotation.unsigned_abs() % 180 == 90 { std::mem::swap(&mut width,&mut height); }
    let seconds = number(&parsed["format"]["duration"]);
    let duration = if seconds > 0.0 { seconds } else { number(&stream["duration"]) };
    let mut out = json!({});
    if width > 0 && height > 0 { out["width"] = json!(width); out["height"] = json!(height); }
    if duration > 0.0 { out["duration"] = json!((duration * 1000.0).round() as u64); }
    let seek = if duration > 1.5 { "0.5" } else { "0" };
    // macOS: /dev/fd/0 là dup nên ffprobe đã đẩy offset chung đi xa — tua về đầu cho ffmpeg (Linux mở lại tệp, vô hại).
    let _ = crate::fd_path::rewind(&mut file);
    let thumb = run(&crate::calls::video::ffmpeg_bin(), file, &["-hide_banner","-loglevel","error","-nostdin","-threads","1","-filter_threads","1",
        "-protocol_whitelist","file,pipe","-format_whitelist","mov,matroska,webm","-ss",seek,"-i",crate::fd_path::STDIN_FILE,
        "-frames:v","1","-vf","scale=min(640\\,iw):-2","-q:v","4","-f","image2pipe","-c:v","mjpeg","pipe:1"],2*1024*1024).await
        .filter(|bytes| bytes.len() > 100 && bytes.starts_with(b"\xff\xd8\xff"));
    (out,thumb)
}

#[cfg(unix)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const MAX_SIPS_INPUT_BYTES: u64 = 150 * 1024 * 1024;

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn sips_input_ext(head: &[u8]) -> &'static str {
    match super::image_size::format(head) {
        Some("png") => "png",
        Some("webp") => "webp",
        Some("bmp") => "bmp",
        Some("gif") => "gif",
        _ => "jpg",
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn sips_args(
    dims: (u32, u32),
    input: &std::path::Path,
    output: &std::path::Path,
) -> Vec<std::ffi::OsString> {
    let (w, h) = dims;
    let mut args: Vec<std::ffi::OsString> = Vec::with_capacity(11);
    if w == 0 || h == 0 || w.max(h) > IMAGE_THUMB_MAX_EDGE {
        args.push("-Z".into());
        args.push(IMAGE_THUMB_MAX_EDGE.to_string().into());
    }
    args.push("-s".into());
    args.push("format".into());
    args.push("jpeg".into());
    args.push("-s".into());
    args.push("formatOptions".into());
    args.push("75".into());
    args.push(input.as_os_str().to_os_string());
    args.push("--out".into());
    args.push(output.as_os_str().to_os_string());
    args
}

#[cfg(unix)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
struct SipsTempDirGuard(std::path::PathBuf);

#[cfg(unix)]
impl Drop for SipsTempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(unix)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn stage_sips_input(
    mut file: File,
) -> Option<(SipsTempDirGuard, std::path::PathBuf, std::path::PathBuf, (u32, u32))> {
    use std::io::{ErrorKind, Read, Write};
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

    crate::fd_path::rewind(&mut file).ok()?;
    let mut head: Vec<u8> = Vec::new();
    Read::by_ref(&mut file)
        .take(256 * 1024u64)
        .read_to_end(&mut head)
        .ok()?;
    let ext: &'static str = sips_input_ext(&head);
    let dims: (u32, u32) = super::image_size::image_size(&head);
    let token: String = crate::auth::random_token().ok()?;
    let dir: std::path::PathBuf =
        std::env::temp_dir().join(format!("ralo-sips-{}-{token}", std::process::id()));
    std::fs::DirBuilder::new().mode(0o700).create(&dir).ok()?;
    let guard = SipsTempDirGuard(dir.clone());
    let in_path: std::path::PathBuf = dir.join(format!("in.{ext}"));
    let mut dst = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&in_path)
        .ok()?;
    let mut written: u64 = head.len() as u64;
    if written > MAX_SIPS_INPUT_BYTES {
        return None;
    }
    dst.write_all(&head).ok()?;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n: usize = match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return None,
        };
        written = written.checked_add(n as u64)?;
        if written > MAX_SIPS_INPUT_BYTES {
            return None;
        }
        dst.write_all(&buf[..n]).ok()?;
    }
    dst.flush().ok()?;
    drop(dst);
    let out_path: std::path::PathBuf = dir.join("out.jpg");
    Some((guard, in_path, out_path, dims))
}

#[cfg(target_os = "macos")]
async fn make_image_thumb_sips(file: File) -> Option<Vec<u8>> {
    let (guard, in_path, out_path, dims) =
        tokio::task::spawn_blocking(move || stage_sips_input(file))
            .await
            .ok()??;

    let args: Vec<std::ffi::OsString> = sips_args(dims, &in_path, &out_path);
    let mut child = Command::new("/usr/bin/sips")
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    match tokio::time::timeout(IMAGE_THUMB_TIMEOUT, child.wait()).await {
        Ok(Ok(status)) if status.success() => {}
        Ok(_) => return None,
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return None;
        }
    }
    tokio::task::spawn_blocking(move || -> Option<Vec<u8>> {
        let meta = std::fs::symlink_metadata(&out_path).ok()?;
        if !meta.is_file() || meta.len() <= 100 || meta.len() > IMAGE_THUMB_MAX_BYTES as u64 {
            return None;
        }
        let bytes = std::fs::read(&out_path).ok()?;
        let res = bytes.starts_with(b"\xff\xd8\xff").then_some(bytes);
        drop(guard);
        res
    })
    .await
    .ok()?
}

pub(crate) async fn make_image_thumb(mut file: File) -> Option<Vec<u8>> {
    #[cfg(target_os = "macos")]
    let fallback_file = file.try_clone().ok();
    let _ = crate::fd_path::rewind(&mut file);
    let via_ffmpeg = run_within(
        &crate::calls::video::ffmpeg_bin(),
        file,
        &[
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-threads",
            "1",
            "-filter_threads",
            "1",
            "-protocol_whitelist",
            "file,pipe",
            "-format_whitelist",
            "image2,image2pipe,jpeg_pipe,png_pipe,webp_pipe,bmp_pipe,gif,gif_pipe,mjpeg",
            "-i",
            crate::fd_path::STDIN_FILE,
            "-frames:v",
            "1",
            "-map_metadata",
            "-1",
            "-vf",
            "scale=min(480\\,iw):min(480\\,ih):force_original_aspect_ratio=decrease,format=yuvj420p",
            "-q:v",
            "6",
            "-f",
            "image2pipe",
            "-c:v",
            "mjpeg",
            "pipe:1",
        ],
        IMAGE_THUMB_MAX_BYTES,
        IMAGE_THUMB_TIMEOUT,
    )
    .await
    .filter(|bytes| bytes.len() > 100 && bytes.starts_with(b"\xff\xd8\xff"));
    if via_ffmpeg.is_some() {
        return via_ffmpeg;
    }
    #[cfg(target_os = "macos")]
    if let Some(file) = fallback_file {
        return make_image_thumb_sips(file).await;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn inherited_video_file_produces_dimensions_duration_and_jpeg_without_leaving_a_temp_file() {
        let output = Command::new("ffmpeg").args(["-hide_banner","-loglevel","error","-threads","1",
            "-f","lavfi","-i","color=c=black:s=32x24:r=5","-t","0.4","-an","-c:v","mpeg4",
            "-movflags","frag_keyframe+empty_moov","-f","mp4","pipe:1"]).output().await.unwrap();
        assert!(output.status.success());
        let root = crate::test_support::Fixture::new();
        let inbox = super::super::file_inbox::FileInbox::new(&root.0,"fake-own",super::super::http::ZaloEndpoints::default(),
            "zpw_sek=fake-cookie","fake-agent",std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)));
        let file = inbox.probe_file(&output.stdout).unwrap();
        let (data,thumb) = probe(file).await;
        assert_eq!(data["width"],32);
        assert_eq!(data["height"],24);
        assert!(data["duration"].as_u64().is_some_and(|duration| (300..=500).contains(&duration)));
        assert!(thumb.unwrap().starts_with(b"\xff\xd8\xff"));
        for dir in std::fs::read_dir(&root.0).unwrap().map(Result::unwrap) {
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(),0);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_closes_stdout_immediately_when_output_exceeds_limit() {
        let file = File::open("/dev/null").unwrap();
        let res = tokio::time::timeout(
            Duration::from_secs(2),
            run(OsStr::new("sh"), file, &["-c", "dd if=/dev/zero bs=4096 count=100 2>/dev/null"], 1024),
        )
        .await;
        assert_eq!(res.unwrap(), None);
    }

    // Tài nguyên (B-cuocgoi): hết giờ ⇒ kill + wait, không để zombie.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn run_timeout_kills_and_reaps_the_child() {
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let pidfile = std::env::temp_dir().join(format!("ralo-test-probe-run-{}-{nonce}.pid", std::process::id()));
        let script = format!("echo $$ > '{}'; exec sleep 30", pidfile.display());
        let started = std::time::Instant::now();
        let res = run_within(OsStr::new("sh"), File::open("/dev/null").unwrap(), &["-c", script.as_str()], 1024, Duration::from_millis(1500)).await;
        let pid = std::fs::read_to_string(&pidfile).unwrap_or_default().trim().to_owned();
        let _ = std::fs::remove_file(&pidfile);
        assert_eq!(res, None);
        assert!(started.elapsed() < Duration::from_secs(10), "không được chờ sleep 30");
        assert!(!pid.is_empty(), "sh chưa kịp ghi pid");
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists(), "tiến trình hết giờ phải bị kill và wait (không còn zombie)");
    }

    #[tokio::test]
    async fn make_image_thumb_scales_portrait_and_landscape_preserving_ratio() {
        let root = crate::test_support::Fixture::new();
        for (name, src, expected) in [
            ("portrait.jpg", "testsrc2=s=960x1280", (360, 480)),
            ("landscape.jpg", "testsrc2=s=1280x720", (480, 270)),
        ] {
            let output = Command::new("ffmpeg")
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-threads",
                    "1",
                    "-f",
                    "lavfi",
                    "-i",
                    src,
                    "-frames:v",
                    "1",
                    "-q:v",
                    "2",
                    "-f",
                    "image2pipe",
                    "-c:v",
                    "mjpeg",
                    "pipe:1",
                ])
                .output()
                .await
                .unwrap();
            assert!(output.status.success(), "{name}: ffmpeg fixture failed");
            let orig = output.stdout;
            let path = root.0.join(name);
            std::fs::write(&path, &orig).unwrap();
            let file = File::open(&path).unwrap();
            let thumb = make_image_thumb(file).await.expect("thumb should be generated");
            assert!(thumb.starts_with(b"\xff\xd8\xff"), "{name}: not jpeg");
            assert!(thumb.len() < orig.len(), "{name}: thumb should be smaller than original");
            assert_eq!(
                crate::zalo::image_size::image_size(&thumb),
                expected,
                "{name}: unexpected thumb dimensions"
            );
        }
    }

    fn png_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
        let len: u32 = u32::try_from(data.len()).unwrap();
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(tag);
        out.extend_from_slice(data);
        let mut crc = flate2::Crc::new();
        crc.update(tag);
        crc.update(data);
        out.extend_from_slice(&crc.sum().to_be_bytes());
    }

    fn build_textured_png(width: u32, height: u32) -> Vec<u8> {
        use std::io::Write as _;
        use flate2::{Compression, write::ZlibEncoder};

        let mut out: Vec<u8> = Vec::new();
        out.extend_from_slice(b"\x89PNG\r\n\x1a\n");

        let mut ihdr: Vec<u8> = Vec::with_capacity(13);
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[8u8, 2u8, 0u8, 0u8, 0u8]);
        png_chunk(&mut out, b"IHDR", &ihdr);

        let row_bytes: usize = 1 + (width as usize) * 3;
        let mut raw: Vec<u8> = Vec::with_capacity(row_bytes * (height as usize));
        for y in 0..height {
            raw.push(0u8);
            for x in 0..width {
                let r: u8 = (x.wrapping_mul(17) ^ y.wrapping_mul(31)) as u8;
                let g: u8 = (x.wrapping_mul(29).wrapping_add(y.wrapping_mul(13))) as u8;
                let b: u8 = ((x.wrapping_add(y)).wrapping_mul(19) ^ (x >> 2)) as u8;
                raw.push(r);
                raw.push(g);
                raw.push(b);
            }
        }

        let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(&raw).unwrap();
        let idat: Vec<u8> = enc.finish().unwrap();
        png_chunk(&mut out, b"IDAT", &idat);
        png_chunk(&mut out, b"IEND", &[]);
        out
    }

    fn fallback_webp_1280x720() -> Vec<u8> {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        STANDARD
            .decode("UklGRk4AAABXRUJQVlA4TEEAAAAv/8SzAAdQvKIUuf8BBW3bMOUPvzuO6H+G//znP//5z3/+85///Oc///nPf/7zn//85z//+c9//vOf//znP/+rAQA=")
            .expect("valid base64 webp fixture")
    }

    #[test]
    fn sips_helpers_detect_extensions_and_avoid_upscaling_small_images() {
        assert_eq!(sips_input_ext(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"), "png");
        assert_eq!(sips_input_ext(b"RIFF\0\0\0\0WEBPVP8 "), "webp");
        assert_eq!(sips_input_ext(b"BM\x36\0\0\0"), "bmp");
        assert_eq!(sips_input_ext(b"GIF89a\x01\0\x01\0"), "gif");
        assert_eq!(sips_input_ext(b"\xff\xd8\xff\xe0\0\x10JFIF"), "jpg");
        assert_eq!(sips_input_ext(b"unknown-header"), "jpg");

        let input = std::path::Path::new("in.png");
        let output = std::path::Path::new("out.jpg");
        let max_edge: String = IMAGE_THUMB_MAX_EDGE.to_string();
        let expected_resized: Vec<std::ffi::OsString> = vec![
            "-Z".into(),
            max_edge.as_str().into(),
            "-s".into(),
            "format".into(),
            "jpeg".into(),
            "-s".into(),
            "formatOptions".into(),
            "75".into(),
            input.as_os_str().to_os_string(),
            "--out".into(),
            output.as_os_str().to_os_string(),
        ];
        assert_eq!(sips_args((960u32, 1280u32), input, output), expected_resized);
        assert_eq!(sips_args((0u32, 0u32), input, output), expected_resized);

        let expected_no_resize: Vec<std::ffi::OsString> = expected_resized[2..].to_vec();
        assert_eq!(sips_args((320u32, 240u32), input, output), expected_no_resize);
    }

    #[cfg(unix)]
    #[test]
    fn stage_sips_input_rewinds_streams_over_256k_and_cleans_temp_dir() {
        use std::io::{Seek, SeekFrom};
        use std::os::unix::fs::PermissionsExt;

        let mut payload: Vec<u8> = build_textured_png(960, 1280);
        if payload.len() <= 256 * 1024 + 4096 {
            payload.resize(256 * 1024 + 8192, 0x5au8);
        }
        let root = crate::test_support::Fixture::new();
        let src_path = root.0.join("src.png");
        std::fs::write(&src_path, &payload).unwrap();
        let mut file = File::open(&src_path).unwrap();
        file.seek(SeekFrom::Start(64u64)).unwrap();

        let (guard, in_path, out_path, dims) =
            stage_sips_input(file).expect("stage_sips_input should succeed");
        assert_eq!(in_path.file_name(), Some(OsStr::new("in.png")));
        assert_eq!(out_path.file_name(), Some(OsStr::new("out.jpg")));
        assert_eq!(dims, (960u32, 1280u32));
        assert_eq!(std::fs::read(&in_path).unwrap(), payload);

        let dir = guard.0.clone();
        assert_eq!(
            std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(&in_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        drop(guard);
        assert!(!dir.exists(), "temp dir must be removed on drop");
    }

    #[tokio::test]
    async fn make_image_thumb_scales_real_png_and_webp_preserving_ratio() {
        let root = crate::test_support::Fixture::new();
        let png_bytes: Vec<u8> = build_textured_png(960, 1280);
        let webp_path = root.0.join("src.webp");
        let webp_bytes: Vec<u8> = match Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-threads",
                "1",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=1280x720",
                "-frames:v",
                "1",
                "-c:v",
                "libwebp",
                "-f",
                "webp",
            ])
            .arg(&webp_path)
            .output()
            .await
        {
            Ok(out) if out.status.success() => std::fs::read(&webp_path)
                .ok()
                .filter(|b| !b.is_empty())
                .unwrap_or_else(fallback_webp_1280x720),
            _ => fallback_webp_1280x720(),
        };

        for (name, orig, expected_fmt, expected_src_dims, expected_thumb_dims) in [
            ("portrait.png", png_bytes, "png", (960u32, 1280u32), (360u32, 480u32)),
            ("landscape.webp", webp_bytes, "webp", (1280u32, 720u32), (480u32, 270u32)),
        ] {
            assert_eq!(
                crate::zalo::image_size::format(&orig),
                Some(expected_fmt),
                "{name}: unexpected format"
            );
            assert_eq!(
                crate::zalo::image_size::image_size(&orig),
                expected_src_dims,
                "{name}: unexpected source dimensions"
            );
            let path = root.0.join(name);
            std::fs::write(&path, &orig).unwrap();
            let file = File::open(&path).unwrap();
            let thumb = make_image_thumb(file).await.expect("thumb should be generated");
            assert!(thumb.starts_with(b"\xff\xd8\xff"), "{name}: not jpeg");
            assert_eq!(
                crate::zalo::image_size::image_size(&thumb),
                expected_thumb_dims,
                "{name}: unexpected thumb dimensions"
            );
            if orig.len() > 16 * 1024 {
                assert!(thumb.len() < orig.len(), "{name}: thumb should be smaller than original");
            }
        }
    }
}
