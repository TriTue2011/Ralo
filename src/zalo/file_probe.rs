use std::{ffi::OsStr, fs::File, process::Stdio, time::Duration};

use serde_json::{Value, json};
use tokio::{io::AsyncReadExt, process::Command};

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
}
