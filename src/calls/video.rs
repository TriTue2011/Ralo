//! Camera encoding and shared latest JPEG with bounded FFmpeg workers.
use std::{collections::HashMap,process::Stdio,sync::{Arc,Mutex,OnceLock,atomic::{AtomicBool,AtomicU64,Ordering},mpsc},thread,time::{Duration,Instant}};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt,AsyncReadExt,AsyncWriteExt,BufReader};
use tokio::sync::{mpsc as tokio_mpsc, watch};
use super::{h264,media::{MediaEvent,VideoPicture,VideoViewer},source::{self,Source}};

pub const MAX_JPEG:usize=512*1024;
pub const FRESH:Duration=Duration::from_secs(3);
const MAX_GOP:usize=2*1024*1024;
const MAX_SOURCE_FRAME:usize=2*1024*1024;
const SOURCE_BUFFER_LIMIT:usize=4*1024*1024;

fn resolve_ffmpeg_bin(env_override:Option<std::ffi::OsString>,candidates:&[std::path::PathBuf])->std::ffi::OsString {
    if let Some(bin)=env_override.filter(|v|!v.is_empty()) {
        return bin;
    }
    for path in candidates {
        if path.is_file() {
            return path.as_os_str().to_os_string();
        }
    }
    std::ffi::OsString::from("ffmpeg")
}

pub(crate) fn ffmpeg_bin()->std::ffi::OsString {
    #[cfg(target_os = "macos")]
    let candidates={
        let mut list=Vec::new();
        if let Ok(exe)=std::env::current_exe() {
            if let Some(exe_dir)=exe.parent() {
                list.push(exe_dir.join("ffmpeg"));
                list.push(exe_dir.join("../Resources/ffmpeg"));
            }
        }
        list.push(std::path::PathBuf::from("/opt/homebrew/bin/ffmpeg"));
        list.push(std::path::PathBuf::from("/usr/local/bin/ffmpeg"));
        list.push(std::path::PathBuf::from("/opt/local/bin/ffmpeg"));
        list
    };
    #[cfg(not(target_os = "macos"))]
    let candidates:Vec<std::path::PathBuf>=Vec::new();
    resolve_ffmpeg_bin(std::env::var_os("FFMPEG_BIN"),&candidates)
}

fn resolve_ffprobe_bin(
    ffprobe_override: Option<std::ffi::OsString>,
    ffmpeg_override: Option<std::ffi::OsString>,
    candidates: &[std::path::PathBuf],
) -> std::ffi::OsString {
    if let Some(bin) = ffprobe_override.filter(|v| !v.is_empty()) {
        return bin;
    }
    if let Some(ffmpeg_bin) = ffmpeg_override.filter(|v| !v.is_empty()) {
        if let Some(sibling) = std::path::Path::new(&ffmpeg_bin).parent().map(|dir| dir.join("ffprobe")) {
            if sibling.is_file() {
                return sibling.into_os_string();
            }
        }
    }
    for path in candidates {
        if path.is_file() {
            return path.as_os_str().to_os_string();
        }
    }
    std::ffi::OsString::from("ffprobe")
}

pub(crate) fn ffprobe_bin() -> std::ffi::OsString {
    #[cfg(target_os = "macos")]
    let candidates = {
        let mut list = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            if let Some(exe_dir) = exe.parent() {
                list.push(exe_dir.join("ffprobe"));
                list.push(exe_dir.join("../Resources/ffprobe"));
            }
        }
        list.push(std::path::PathBuf::from("/opt/homebrew/bin/ffprobe"));
        list.push(std::path::PathBuf::from("/usr/local/bin/ffprobe"));
        list.push(std::path::PathBuf::from("/opt/local/bin/ffprobe"));
        list
    };
    #[cfg(not(target_os = "macos"))]
    let candidates: Vec<std::path::PathBuf> = Vec::new();
    resolve_ffprobe_bin(std::env::var_os("FFPROBE_BIN"), std::env::var_os("FFMPEG_BIN"), &candidates)
}

pub struct VideoFrame { pub bytes:Vec<u8>, pub key:bool, pub generation:u64 }

pub const DEFAULT_VIDEO_WIDTH: u32 = 1280;
pub const DEFAULT_VIDEO_HEIGHT: u32 = 720;
pub const DEFAULT_VIDEO_FPS: u32 = 24;
pub const DEFAULT_VIDEO_BITRATE_KBPS: u32 = 900;
pub const MAX_VIDEO_BITRATE_KBPS: u32 = 2000;
const GOP_SECONDS: u32 = 3;
const ADAPT_MAX_LEVEL: usize = 3;
const PLI_RESTART_MIN_GAP: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Profile { width:u32, height:u32, fps:u32, bitrate:u32 }
impl Profile {
    pub fn from_settings(settings:&serde_json::Value)->Result<Self,()> {
        let video=&settings["video"];
        let field=|key:&str,default:u32,min:u32,max:u32|{
            let value=video[key].as_u64().unwrap_or(u64::from(default));
            u32::try_from(value).ok().filter(|n|(min..=max).contains(n)).ok_or(())
        };
        Ok(Self {
            width: field("width", DEFAULT_VIDEO_WIDTH, 160, 1280)? & !1,
            height: field("height", DEFAULT_VIDEO_HEIGHT, 120, 720)? & !1,
            fps: field("fps", DEFAULT_VIDEO_FPS, 5, 30)?,
            bitrate: field("bitrate_kbps", DEFAULT_VIDEO_BITRATE_KBPS, 50, MAX_VIDEO_BITRATE_KBPS)?,
        })
    }
    fn scaled(self,level:usize)->Self {
        const LEVELS: [(f64, f64, f64); 4] = [
            (1.0, 1.0, 1.0),
            (0.75, 1.0, 7.0 / 9.0),
            (0.5, 1.0, 5.0 / 9.0),
            (0.5, 15.0 / 24.0, 3.0 / 9.0),
        ];
        let (size,rate,kbps)=LEVELS[level.min(ADAPT_MAX_LEVEL)];
        let even=|n:u32|(f64::from(n)*size/2.0).round_ties_even().max(1.0) as u32*2;
        Self {width:even(self.width),height:even(self.height),fps:(f64::from(self.fps)*rate).round_ties_even().max(5.0) as u32,
            bitrate:(f64::from(self.bitrate)*kbps).round_ties_even().max(40.0) as u32}
    }
}

#[derive(Clone,Copy,Default)]
pub struct Feedback {pub nack:u64,pub pli:u64,pub blocks:u64,pub loss:u8,pub jitter:u32}

#[derive(Default)]
struct Adapt {level:usize,recent:u8,changed:u64,last_bad:u64,up_wait:u64,last_up:Option<u64>}
impl Adapt {
    fn sample(&mut self,prev:Feedback,current:Feedback,seconds:u64)->Option<usize> {
        let bad=seconds>=10&&(current.blocks>prev.blocks&&(current.loss>=13||current.jitter>=3600)
            ||current.nack.saturating_sub(prev.nack)>=30||current.pli.saturating_sub(prev.pli)>=3);
        if bad {self.last_bad=seconds;}
        self.recent=(self.recent<<1|u8::from(bad))&7;
        if self.up_wait==0 {self.up_wait=15;}
        let age=seconds-self.changed;
        let quiet=seconds-self.last_bad;
        if self.level<ADAPT_MAX_LEVEL&&age>=6&&self.recent.count_ones()>=2 {
            if self.last_up.is_some_and(|at|seconds-at<20){self.up_wait=(self.up_wait*2).min(120);}
            self.level+=1;
        }else if self.level>0&&!bad&&quiet>=self.up_wait&&age>=self.up_wait {
            self.last_up=Some(seconds);
            self.level-=1;
        }else{
            if age>=60&&quiet>=60 {self.up_wait=15;}
            return None;
        }
        self.changed=seconds;
        self.recent=0;
        Some(self.level)
    }
}

fn gop_frames(fps: u32) -> u32 {
    fps.max(1u32).saturating_mul(GOP_SECONDS)
}

fn keyint_min_frames(fps: u32) -> u32 {
    (gop_frames(fps) / 2u32).max(1u32)
}

fn bufsize_kbps(bitrate: u32) -> u32 {
    bitrate.saturating_mul(2u32).max(100u32)
}

#[derive(Default)]
struct PliGate {
    last_restart: Option<Instant>,
}

impl PliGate {
    fn allow(&mut self, now: Instant, first_key_sent: bool) -> bool {
        // Wait for the replacement encoder to emit its first IDR before replacing it again.
        if !first_key_sent {
            return false;
        }
        if let Some(prev) = self.last_restart {
            if now.saturating_duration_since(prev) < PLI_RESTART_MIN_GAP {
                return false;
            }
        }
        self.last_restart = Some(now);
        true
    }
}

pub struct KeyRequest {
    tx: watch::Sender<u64>,
}

impl Default for KeyRequest {
    fn default() -> Self {
        Self::new()
    }
}

impl KeyRequest {
    pub fn new() -> Self {
        let (tx, _) = watch::channel(0u64);
        Self { tx }
    }

    pub fn request(&self) {
        self.tx.send_modify(|n| *n = n.wrapping_add(1u64));
    }

    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.tx.subscribe()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoError { FfmpegMissing, Failed }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VideoEncoder { Libx264, H264VideoToolbox }

static ENCODER_CACHE: std::sync::OnceLock<Mutex<Option<(std::ffi::OsString, VideoEncoder)>>> = std::sync::OnceLock::new();

fn parse_encoders_output(stdout: &str) -> (bool, bool) {
    let mut has_libx264 = false;
    let mut has_videotoolbox = false;
    for line in stdout.lines() {
        let mut parts = line.split_whitespace();
        let (Some(flags), Some(name)) = (parts.next(), parts.next()) else { continue; };
        if flags.len() == 6 && flags.starts_with('V') && flags.bytes().all(|b| b.is_ascii_uppercase() || b == b'.') {
            has_libx264 |= name == "libx264";
            has_videotoolbox |= name == "h264_videotoolbox";
        }
    }
    (has_libx264, has_videotoolbox)
}

fn select_video_encoder(is_macos: bool, has_libx264: bool, has_videotoolbox: bool) -> VideoEncoder {
    if is_macos {
        VideoEncoder::H264VideoToolbox
    } else if has_libx264 {
        VideoEncoder::Libx264
    } else if has_videotoolbox {
        VideoEncoder::H264VideoToolbox
    } else {
        VideoEncoder::Libx264
    }
}

/// Dò bộ mã hoá có TRẦN thời gian: ffmpeg treo thì kill + wait, không giữ mãi một luồng spawn_blocking (trước đây `.output()` chờ vô hạn).
const ENCODER_PROBE_TIMEOUT:Duration=Duration::from_secs(10);

fn probe_encoders(binary: &std::ffi::OsStr) -> Result<(bool, bool), std::io::Error> {
    probe_encoders_within(binary, ENCODER_PROBE_TIMEOUT)
}

fn probe_encoders_within(binary: &std::ffi::OsStr, timeout: Duration) -> Result<(bool, bool), std::io::Error> {
    use std::io::Read;
    let mut child = std::process::Command::new(binary)
        .args(["-hide_banner", "-loglevel", "error", "-encoders"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdout = child.stdout.take().ok_or_else(|| std::io::Error::other("khong_co_stdout"))?;
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = (&mut stdout).take(1_048_576u64).read_to_end(&mut bytes);
        let _ = tx.send(bytes);
    });
    match rx.recv_timeout(timeout) {
        Ok(bytes) => {
            let _ = child.wait();
            let _ = reader.join();
            Ok(parse_encoders_output(&String::from_utf8_lossy(&bytes)))
        }
        Err(_) => {
            // Hết giờ (hoặc luồng đọc chết): kill + wait để không còn tiến trình mồ côi/zombie; luồng đọc tự thoát khi ống đóng.
            let _ = child.kill();
            let _ = child.wait();
            Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "ffmpeg_dò_bộ_mã_hoá_hết_giờ"))
        }
    }
}

fn detect_video_encoder_cached(binary: &std::ffi::OsStr, is_macos: bool) -> Result<VideoEncoder, VideoError> {
    if is_macos {
        return Ok(VideoEncoder::H264VideoToolbox);
    }
    let cache = ENCODER_CACHE.get_or_init(|| Mutex::new(None));
    {
        let cached = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((path, enc)) = cached.as_ref() {
            if path.as_os_str() == binary {
                return Ok(*enc);
            }
        }
    }
    match probe_encoders(binary) {
        Ok((has_x264, has_vt)) => {
            let enc = select_video_encoder(false, has_x264, has_vt);
            let mut cached = cache.lock().unwrap_or_else(|e| e.into_inner());
            *cached = Some((binary.to_os_string(), enc));
            Ok(enc)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Err(VideoError::FfmpegMissing),
        Err(_) => Ok(VideoEncoder::Libx264),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct VideoProbe {
    pub codec_name: String,
    pub profile: String,
    pub has_b_frames: i32,
    pub width: u32,
    pub height: u32,
    pub fps: Option<f64>,
    pub bit_rate_kbps: Option<u32>,
    pub pix_fmt: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VideoMode {
    Passthrough,
    Transcode(VideoEncoder),
}

fn parse_frame_rate(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "N/A" {
        return None;
    }
    let fps = if let Some((num_raw, den_raw)) = trimmed.split_once('/') {
        let num = num_raw.trim().parse::<f64>().ok()?;
        let den = den_raw.trim().parse::<f64>().ok()?;
        if !num.is_finite() || !den.is_finite() || num <= 0.0 || den <= 0.0 {
            return None;
        }
        num / den
    } else {
        trimmed.parse::<f64>().ok()?
    };
    (fps.is_finite() && (0.5..=120.0).contains(&fps)).then_some(fps)
}

fn parse_ffprobe_output(stdout: &[u8]) -> Option<VideoProbe> {
    let value = serde_json::from_slice::<serde_json::Value>(stdout).ok()?;
    let stream = value["streams"].as_array()?.first()?;
    let codec_name = stream["codec_name"].as_str()?.trim().to_owned();
    if codec_name.is_empty() {
        return None;
    }
    let profile = stream["profile"].as_str().unwrap_or("").trim().to_owned();
    let width = stream["width"]
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .filter(|&n| n > 0)?;
    let height = stream["height"]
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .filter(|&n| n > 0)?;
    let has_b_frames = stream["has_b_frames"]
        .as_i64()
        .and_then(|v| i32::try_from(v).ok())
        .unwrap_or(-1);
    let fps = stream["avg_frame_rate"]
        .as_str()
        .and_then(parse_frame_rate)
        .or_else(|| stream["r_frame_rate"].as_str().and_then(parse_frame_rate));
    let bit_rate_kbps = stream["bit_rate"]
        .as_str()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .or_else(|| stream["bit_rate"].as_u64())
        .map(|bps| bps / 1000u64)
        .and_then(|kbps| u32::try_from(kbps).ok())
        .filter(|&n| n > 0);
    let pix_fmt = stream["pix_fmt"]
        .as_str()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    Some(VideoProbe {
        codec_name,
        profile,
        has_b_frames,
        width,
        height,
        fps,
        bit_rate_kbps,
        pix_fmt,
    })
}

fn parse_passthrough_enabled(val: Option<&str>) -> bool {
    !val.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

fn video_passthrough_enabled() -> bool {
    parse_passthrough_enabled(std::env::var("ZALO_VIDEO_PASSTHROUGH").ok().as_deref())
}

const PASSTHROUGH_MAX_DIM: u32 = 4096;
const PASSTHROUGH_MAX_KBPS_CAP: u32 = 50_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PassthroughLimits {
    max_size: Option<(u32, u32)>,
    max_kbps: Option<u32>,
}

impl PassthroughLimits {
    fn is_relaxed(self) -> bool {
        self.max_size.is_some() || self.max_kbps.is_some()
    }

    fn from_env_values(max_size: Option<&str>, max_kbps: Option<&str>) -> Self {
        Self {
            max_size: parse_passthrough_max(max_size),
            max_kbps: parse_passthrough_max_kbps(max_kbps),
        }
    }
}

fn parse_passthrough_max(val: Option<&str>) -> Option<(u32, u32)> {
    let trimmed = val?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (w_raw, h_raw) = trimmed.split_once(['x', 'X'])?;
    let w = w_raw.trim().parse::<u32>().ok()?;
    let h = h_raw.trim().parse::<u32>().ok()?;
    ((2..=PASSTHROUGH_MAX_DIM).contains(&w) && (2..=PASSTHROUGH_MAX_DIM).contains(&h))
        .then_some((w, h))
}

fn parse_passthrough_max_kbps(val: Option<&str>) -> Option<u32> {
    let trimmed = val?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let kbps = trimmed.parse::<u32>().ok()?;
    (1..=PASSTHROUGH_MAX_KBPS_CAP).contains(&kbps).then_some(kbps)
}

fn passthrough_limits_from_env() -> PassthroughLimits {
    PassthroughLimits::from_env_values(
        std::env::var("ZALO_VIDEO_PASSTHROUGH_MAX").ok().as_deref(),
        std::env::var("ZALO_VIDEO_PASSTHROUGH_MAX_KBPS").ok().as_deref(),
    )
}

fn can_passthrough_with_limits(probe: &VideoProbe, target: Profile, limits: PassthroughLimits) -> bool {
    if !probe.codec_name.eq_ignore_ascii_case("h264") {
        return false;
    }
    if !matches!(
        probe.profile.to_ascii_lowercase().as_str(),
        "baseline" | "constrained baseline" | "main" | "high"
    ) {
        return false;
    }
    if let Some(ref fmt) = probe.pix_fmt {
        if !matches!(fmt.to_ascii_lowercase().as_str(), "yuv420p" | "yuvj420p") {
            return false;
        }
    }
    if probe.has_b_frames != 0 {
        return false;
    }
    if probe.width == 0 || probe.height == 0 || probe.width % 2 != 0 || probe.height % 2 != 0 {
        return false;
    }
    let default_max_w: u32 = target.width.saturating_mul(9) / 8;
    let default_max_h: u32 = target.height.saturating_mul(4) / 3;
    let default_max_pixels: u64 = u64::from(target.width) * u64::from(target.height) * 3u64 / 2u64;
    let default_max_fps: f64 = (f64::from(target.fps) * 1.35).min(f64::from(target.fps) + 5.0);
    let default_max_kbps: u32 = target.bitrate.saturating_mul(2);

    let (max_w, max_h, max_pixels, max_fps) = if let Some((ov_w, ov_h)) = limits.max_size {
        (
            default_max_w.max(ov_w),
            default_max_h.max(ov_h),
            default_max_pixels.max(u64::from(ov_w) * u64::from(ov_h)),
            default_max_fps.max(30.0),
        )
    } else {
        (default_max_w, default_max_h, default_max_pixels, default_max_fps)
    };

    let pixels: u64 = u64::from(probe.width) * u64::from(probe.height);
    if probe.width > max_w || probe.height > max_h || pixels > max_pixels {
        return false;
    }
    let Some(fps) = probe.fps else {
        return false;
    };
    if !fps.is_finite() || fps <= 0.0 || fps > max_fps {
        return false;
    }
    let max_kbps = match (limits.max_kbps, limits.max_size) {
        (Some(explicit), _) => default_max_kbps.max(explicit),
        (None, Some((ov_w, ov_h))) => {
            let target_pixels: u64 = u64::from(target.width).saturating_mul(u64::from(target.height)).max(1u64);
            let ov_pixels: u64 = u64::from(ov_w).saturating_mul(u64::from(ov_h));
            let scaled: u32 = u32::try_from(
                u64::from(default_max_kbps).saturating_mul(ov_pixels).div_ceil(target_pixels),
            )
            .unwrap_or(u32::MAX);
            default_max_kbps.max(scaled)
        }
        (None, None) => default_max_kbps,
    };
    if let Some(kbps) = probe.bit_rate_kbps {
        if kbps > max_kbps {
            return false;
        }
    }
    true
}

fn can_passthrough(probe: &VideoProbe, target: Profile) -> bool {
    can_passthrough_with_limits(probe, target, PassthroughLimits::default())
}

fn decide_video_mode_with_limits(
    probe: Option<&VideoProbe>,
    profile: Profile,
    encoder: VideoEncoder,
    passthrough_enabled: bool,
    limits: PassthroughLimits,
) -> VideoMode {
    if passthrough_enabled && probe.is_some_and(|p| can_passthrough_with_limits(p, profile, limits)) {
        VideoMode::Passthrough
    } else {
        VideoMode::Transcode(encoder)
    }
}

fn decide_video_mode(
    probe: Option<&VideoProbe>,
    profile: Profile,
    encoder: VideoEncoder,
    passthrough_enabled: bool,
) -> VideoMode {
    decide_video_mode_with_limits(probe, profile, encoder, passthrough_enabled, PassthroughLimits::default())
}

fn effective_transcode_size(profile: Profile, probe: Option<&VideoProbe>) -> (u32, u32) {
    if let Some(p) = probe {
        if p.width > 0 && p.height > 0 && p.width <= profile.width && p.height <= profile.height {
            return ((p.width & !1u32).max(2u32), (p.height & !1u32).max(2u32));
        }
    }
    (profile.width, profile.height)
}

fn resolved_source_info(
    mode: VideoMode,
    profile: Profile,
    probe: Option<&VideoProbe>,
    level: usize,
    restarts: u32,
    pli_restarts: u32,
) -> super::media::VideoSourceInfo {
    let level = level.min(u8::MAX as usize) as u8;
    match (mode, probe) {
        (VideoMode::Passthrough, Some(p)) => super::media::VideoSourceInfo {
            passthrough: true,
            width: p.width,
            height: p.height,
            fps: p
                .fps
                .map(|f| f.round().clamp(1.0, 120.0) as u32)
                .unwrap_or(profile.fps),
            kbps: p.bit_rate_kbps,
            level,
            restarts,
            pli_restarts,
        },
        _ => {
            let (width, height) = probe.map(|_| effective_transcode_size(profile, probe)).unwrap_or((0, 0));
            super::media::VideoSourceInfo {
                passthrough: false,
                width,
                height,
                fps: profile.fps,
                kbps: Some(profile.bitrate),
                level,
                restarts,
                pli_restarts,
            }
        }
    }
}

fn same_aspect_ratio(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> bool {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return false;
    }
    let lhs = u64::from(src_w) * u64::from(dst_h);
    let rhs = u64::from(src_h) * u64::from(dst_w);
    lhs.abs_diff(rhs).saturating_mul(100u64) <= lhs.max(rhs)
}

fn build_video_filter(profile: Profile, probe: Option<&VideoProbe>) -> String {
    if probe.is_none() {
        let Profile { width, height, fps, .. } = profile;
        // Pad only oversized sources before scaling, retaining the original dimensions
        // for the decision. Small sources keep their own canvas without upscaling.
        return format!(
            "pad=w='if(gt(iw,{width})+gt(ih,{height}),ceil(max(iw,ih*{width}/{height})/2)*2,iw)':h='if(gt(iw,{width})+gt(ih,{height}),ceil(max(ih,iw*{height}/{width})/2)*2,ih)':x=(ow-iw)/2:y=(oh-ih)/2,scale='min({width},iw)':'min({height},ih)':force_original_aspect_ratio=decrease:force_divisible_by=2,fps={fps},format=yuv420p"
        );
    }
    let (width, height) = effective_transcode_size(profile, probe);
    let fps = profile.fps;
    let drop_fps_first = probe
        .and_then(|p| p.fps)
        .is_some_and(|src_fps| src_fps > f64::from(fps) + 1.0);
    if probe.is_some_and(|p| p.width == width && p.height == height) {
        format!("fps={fps},format=yuv420p")
    } else if probe.is_some_and(|p| same_aspect_ratio(p.width, p.height, width, height)) {
        if drop_fps_first {
            format!("fps={fps},scale={width}:{height},format=yuv420p")
        } else {
            format!("scale={width}:{height},fps={fps},format=yuv420p")
        }
    } else if drop_fps_first {
        format!(
            "fps={fps},scale={width}:{height}:force_original_aspect_ratio=decrease,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2,format=yuv420p"
        )
    } else {
        format!(
            "scale={width}:{height}:force_original_aspect_ratio=decrease,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2,fps={fps},format=yuv420p"
        )
    }
}

fn source_args_for_mode(
    input: Vec<String>,
    profile: Profile,
    mode: VideoMode,
    probe: Option<&VideoProbe>,
) -> Vec<String> {
    match mode {
        VideoMode::Passthrough => {
            let mut args = vec![
                "-hide_banner",
                "-loglevel",
                "error",
                "-nostdin",
                "-threads",
                "1",
                "-max_alloc",
                "16777216",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
            args.extend(input);
            args.extend(
                [
                    "-an",
                    "-c:v",
                    "copy",
                    "-bsf:v",
                    "h264_mp4toannexb,h264_metadata=aud=insert",
                    "-flush_packets",
                    "1",
                    "-f",
                    "h264",
                    "pipe:1",
                ]
                .into_iter()
                .map(str::to_owned),
            );
            args
        }
        VideoMode::Transcode(encoder) => {
            let Profile { fps, bitrate, .. } = profile;
            let mut args = vec![
                "-hide_banner",
                "-loglevel",
                "error",
                "-nostdin",
                "-threads",
                "1",
                "-filter_threads",
                "1",
                "-max_alloc",
                "16777216",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
            args.extend(input);
            args.extend(["-an", "-sws_flags", "fast_bilinear", "-vf"].into_iter().map(str::to_owned));
            args.push(build_video_filter(profile, probe));
            match encoder {
                VideoEncoder::Libx264 => {
                    args.extend(
                        [
                            "-c:v",
                            "libx264",
                            "-profile:v",
                            "baseline",
                            "-level",
                            "3.1",
                            // Chosen over veryfast based on ha200 CPU benchmark in tham-khao/SO-DO-MEDIA.md.
                            "-preset",
                            "superfast",
                            "-tune",
                            "zerolatency",
                            "-b:v",
                        ]
                        .into_iter()
                        .map(str::to_owned),
                    );
                    args.push(format!("{bitrate}k"));
                    args.extend(["-maxrate"].into_iter().map(str::to_owned));
                    args.push(format!("{bitrate}k"));
                    args.extend(["-bufsize"].into_iter().map(str::to_owned));
                    args.push(format!("{}k", bufsize_kbps(bitrate)));
                    args.extend([
                        "-g".to_owned(),
                        gop_frames(fps).to_string(),
                        "-keyint_min".to_owned(),
                        keyint_min_frames(fps).to_string(),
                        "-sc_threshold".to_owned(),
                        "0".to_owned(),
                        "-bf".to_owned(),
                        "0".to_owned(),
                        "-x264-params".to_owned(),
                        "aud=1:repeat-headers=1".to_owned(),
                        "-flush_packets".to_owned(),
                        "1".to_owned(),
                        "-f".to_owned(),
                        "h264".to_owned(),
                        "pipe:1".to_owned(),
                    ]);
                }
                VideoEncoder::H264VideoToolbox => {
                    args.extend(
                        [
                            "-c:v",
                            "h264_videotoolbox",
                            "-realtime",
                            "1",
                            "-allow_sw",
                            "1",
                            "-profile:v",
                            "baseline",
                            "-level",
                            "3.1",
                            "-b:v",
                        ]
                        .into_iter()
                        .map(str::to_owned),
                    );
                    args.push(format!("{bitrate}k"));
                    args.extend(["-maxrate"].into_iter().map(str::to_owned));
                    args.push(format!("{bitrate}k"));
                    args.extend(["-bufsize"].into_iter().map(str::to_owned));
                    args.push(format!("{}k", bufsize_kbps(bitrate)));
                    args.extend([
                        "-g".to_owned(),
                        gop_frames(fps).to_string(),
                        "-bf".to_owned(),
                        "0".to_owned(),
                        "-bsf:v".to_owned(),
                        "h264_metadata=aud=insert".to_owned(),
                        "-flush_packets".to_owned(),
                        "1".to_owned(),
                        "-f".to_owned(),
                        "h264".to_owned(),
                        "pipe:1".to_owned(),
                    ]);
                }
            }
            args
        }
    }
}

#[allow(dead_code)]
fn source_args_with_probe(
    input: Vec<String>,
    profile: Profile,
    encoder: VideoEncoder,
    probe: Option<&VideoProbe>,
    passthrough_enabled: bool,
) -> Vec<String> {
    let mode = decide_video_mode(probe, profile, encoder, passthrough_enabled);
    source_args_for_mode(input, profile, mode, probe)
}

#[allow(dead_code)]
fn source_args_for(input: Vec<String>, profile: Profile, encoder: VideoEncoder) -> Vec<String> {
    source_args_with_probe(input, profile, encoder, None, false)
}

#[allow(dead_code)]
fn source_args(input:Vec<String>,profile:Profile)->Vec<String> {
    source_args_for(input,profile,VideoEncoder::Libx264)
}

fn key_frame(bytes:&[u8])->bool {
    let mut i=0;while i+4<=bytes.len(){let n=if bytes[i..].starts_with(&[0,0,0,1]){4}else if bytes[i..].starts_with(&[0,0,1]){3}else{i+=1;continue;};if i+n<bytes.len()&&matches!(bytes[i+n]&0x1f,5|7){return true;}i+=n;}false
}
fn access_units(buffer:&mut Vec<u8>,flush:bool,generation:u64)->Vec<VideoFrame> {
    let mut starts=buffer.windows(4).enumerate().filter_map(|(i,window)|
        (window==[0,0,1,9]).then(||if i>0&&buffer[i-1]==0{i-1}else{i})).collect::<Vec<_>>();
    if flush {starts.push(buffer.len());}
    let frames=starts.windows(2).filter_map(|range| {
        let bytes=&buffer[range[0]..range[1]];
        (bytes.len()<=MAX_SOURCE_FRAME).then(||VideoFrame {key:key_frame(bytes),bytes:bytes.to_vec(),generation})
    }).collect();
    if let Some(&last)=starts.last(){buffer.drain(..last);}
    if buffer.len()>SOURCE_BUFFER_LIMIT {buffer.drain(..buffer.len()-4);}
    frames
}

pub async fn source(
    source: Source,
    profile: Profile,
    generation: u64,
    allow_loopback: bool,
    tx: tokio_mpsc::Sender<VideoFrame>,
    feedback: Arc<Mutex<Feedback>>,
    source_info: Arc<Mutex<Option<(u64, super::media::VideoSourceInfo)>>>,
    key_req: Arc<KeyRequest>,
) -> Result<(), VideoError> {
    let adapt_enabled = !std::env::var("ZALO_PC_VIDEO_ADAPT").is_ok_and(|v| {
        matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no")
    });
    let start = tokio::time::Instant::now();
    let mut timer = tokio::time::interval_at(start + Duration::from_secs(2), Duration::from_secs(2));
    let mut adapt = Adapt::default();
    let mut previous = *feedback.lock().unwrap_or_else(|e| e.into_inner());
    let mut restarts: u32 = 0u32;
    let mut pli_restarts: u32 = 0u32;
    loop {
        let replayed = source.replay().map_err(|_| VideoError::Failed)?;
        // Fresh for every encoder, including restarts caused by adaptation.
        let first_key_sent = AtomicBool::new(false);
        let encode_fut = encode(
            replayed,
            profile.scaled(adapt.level),
            generation,
            allow_loopback,
            &tx,
            &source_info,
            adapt.level,
            restarts,
            pli_restarts,
            &first_key_sent,
            &key_req,
        );
        tokio::pin!(encode_fut);
        loop {
            tokio::select! {
                result = &mut encode_fut => return result,
                _ = timer.tick() => {
                    let current = *feedback.lock().unwrap_or_else(|e| e.into_inner());
                    if adapt_enabled {
                        let update = adapt.sample(previous, current, start.elapsed().as_secs());
                        previous = current;
                        if update.is_some() {
                            let keep_passthrough = passthrough_limits_from_env().is_relaxed()
                                && source_info
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .is_some_and(|(g, info)| g == generation && info.passthrough);
                            if !keep_passthrough {
                                if let Some((_, info)) = *source_info.lock().unwrap_or_else(|e| e.into_inner()) {
                                    restarts = info.restarts;
                                    pli_restarts = info.pli_restarts;
                                }
                                restarts = restarts.saturating_add(1u32);
                                break;
                            }
                        }
                    } else {
                        previous = current;
                    }
                }
            }
        }
    }
}

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const PROBE_MAX_BYTES: u64 = 65_536u64;
const PROBE_CACHE_TTL: Duration = Duration::from_secs(600);
const PROBE_MISS_TTL: Duration = Duration::from_secs(60);
const PROBE_CACHE_MAX: usize = 64usize;

#[derive(Clone)]
struct ProbeCacheEntry {
    at: Instant,
    probe: Option<VideoProbe>,
    passthrough_blocked: bool,
}

static PROBE_CACHE: OnceLock<Mutex<HashMap<[u8; 32], ProbeCacheEntry>>> = OnceLock::new();

fn probe_cache_key(source: &Source) -> Option<[u8; 32]> {
    let Source::Network(url) = source else {
        return None;
    };
    if !matches!(url.scheme(), "rtsp" | "rtsps" | "rtmp" | "rtmps") {
        return None;
    }
    let key: [u8; 32] = Sha256::digest(url.as_str().as_bytes()).into();
    Some(key)
}

fn probe_cache_entry_valid(entry: &ProbeCacheEntry, now: Instant) -> bool {
    let ttl = if entry.probe.is_some() { PROBE_CACHE_TTL } else { PROBE_MISS_TTL };
    now.saturating_duration_since(entry.at) < ttl
}

fn probe_cache_get(key: &[u8; 32]) -> Option<(Option<VideoProbe>, bool)> {
    let cache = PROBE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = cache.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    if let Some(entry) = map.get(key) {
        if probe_cache_entry_valid(entry, now) {
            return Some((entry.probe.clone(), entry.passthrough_blocked));
        }
    }
    map.remove(key);
    None
}

fn probe_cache_put(key: [u8; 32], probe: Option<VideoProbe>) {
    let cache = PROBE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = cache.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    map.retain(|_, entry| probe_cache_entry_valid(entry, now));
    if map.len() >= PROBE_CACHE_MAX && !map.contains_key(&key) {
        if let Some(oldest_key) = map.iter().min_by_key(|(_, e)| e.at).map(|(k, _)| *k) {
            map.remove(&oldest_key);
        }
    }
    map.insert(
        key,
        ProbeCacheEntry {
            at: now,
            probe,
            passthrough_blocked: false,
        },
    );
}

fn probe_cache_block_passthrough(key: &[u8; 32]) {
    let cache = PROBE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = map.get_mut(key) {
        entry.passthrough_blocked = true;
    } else {
        let now = Instant::now();
        map.retain(|_, entry| probe_cache_entry_valid(entry, now));
        if map.len() >= PROBE_CACHE_MAX {
            if let Some(oldest_key) = map.iter().min_by_key(|(_, e)| e.at).map(|(k, _)| *k) {
                map.remove(&oldest_key);
            }
        }
        map.insert(
            *key,
            ProbeCacheEntry {
                at: now,
                probe: None,
                passthrough_blocked: true,
            },
        );
    }
}

fn ffprobe_args(input: Vec<String>) -> Vec<String> {
    let mut args = [
        "-hide_banner",
        "-v",
        "error",
        "-analyzeduration",
        "2000000",
        "-probesize",
        "500000",
        "-select_streams",
        "v:0",
        "-show_entries",
        "stream=codec_name,profile,has_b_frames,width,height,avg_frame_rate,r_frame_rate,bit_rate,pix_fmt",
        "-of",
        "json",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect::<Vec<_>>();
    args.extend(input);
    args
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn probe_source(source: Source, allow_loopback: bool) -> Option<VideoProbe> {
    let mut input = source::Input::prepare(source, allow_loopback).await.ok()?;
    if input.test || input.args.is_empty() {
        return None;
    }
    let args = ffprobe_args(std::mem::take(&mut input.args));
    let mut child = input.spawn_command(ffprobe_bin(), args).ok()?;
    let stdin = child.stdin.take();
    let stdout = child.stdout.take()?;
    let _feed_guard = AbortOnDrop(tokio::spawn(async move {
        let _ = input.feed(stdin).await;
    }));
    let read_and_wait = async {
        let mut buf = Vec::new();
        stdout.take(PROBE_MAX_BYTES + 1u64).read_to_end(&mut buf).await.ok()?;
        if u64::try_from(buf.len()).ok()? > PROBE_MAX_BYTES {
            return None;
        }
        let status = child.wait().await.ok()?;
        if !status.success() {
            return None;
        }
        parse_ffprobe_output(&buf)
    };
    match tokio::time::timeout(PROBE_TIMEOUT, read_and_wait).await {
        Ok(Some(probe)) => Some(probe),
        _ => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            None
        }
    }
}

// Keep capture/RTSP and decoding alive across PLI. Only the raw-frame encoder is replaced.
// A watch slot bounds buffering to the latest decoded frame while an encoder starts.
async fn run_transcoder(
    source: Source,
    profile: Profile,
    generation: u64,
    allow_loopback: bool,
    encoder: VideoEncoder,
    probe: Option<&VideoProbe>,
    tx: &tokio_mpsc::Sender<VideoFrame>,
    first_key_sent: &AtomicBool,
    key_req: &KeyRequest,
    source_info: &Arc<Mutex<Option<(u64, super::media::VideoSourceInfo)>>>,
) -> (Result<(), VideoError>, u64) {
    let result = async {
        let mut input = source::Input::prepare(source, allow_loopback).await.map_err(|_| VideoError::Failed)?;
        let input_args = if input.test {
            vec!["-re".into(), "-f".into(), "lavfi".into(), "-i".into(),
                format!("testsrc2=size={}x{}:rate={}", profile.width, profile.height, profile.fps)]
        } else { std::mem::take(&mut input.args) };
        let mut args: Vec<String> = ["-hide_banner", "-loglevel", "error", "-nostdin", "-threads", "1", "-filter_threads", "1", "-max_alloc", "16777216"]
            .into_iter().map(str::to_owned).collect();
        args.extend(input_args);
        args.extend(["-an", "-sws_flags", "fast_bilinear", "-vf"].into_iter().map(str::to_owned));
        args.push(build_video_filter(profile, probe));
        args.extend(["-threads:v", "1", "-pix_fmt", "yuv420p", "-f", "yuv4mpegpipe", "-flush_packets", "1", "pipe:1"].into_iter().map(str::to_owned));
        let mut capture = input.spawn_io(args).map_err(ffmpeg_spawn_error)?;
        let stdin = capture.stdin.take();
        let _feed = AbortOnDrop(tokio::spawn(async move { let _ = input.feed(stdin).await; }));
        let stdout = capture.stdout.take().ok_or(VideoError::Failed)?;
        let mut reader = BufReader::new(stdout);
        let mut header = Vec::new();
        tokio::time::timeout(Duration::from_secs(10), reader.read_until(b'\n', &mut header))
            .await.map_err(|_| VideoError::Failed)?.map_err(|_| VideoError::Failed)?;
        let text = std::str::from_utf8(&header).map_err(|_| VideoError::Failed)?;
        let dimension = |prefix: char| text.split_whitespace().find_map(|v| v.strip_prefix(prefix)?.parse::<usize>().ok());
        let (width, height) = (dimension('W').ok_or(VideoError::Failed)?, dimension('H').ok_or(VideoError::Failed)?);
        if !text.starts_with("YUV4MPEG2 ") || width == 0 || height == 0
            || width > profile.width as usize || height > profile.height as usize {
            return Err(VideoError::Failed);
        }
        let frame_size = width * height * 3 / 2;
        let (raw_tx, raw_rx) = watch::channel::<Option<Arc<Vec<u8>>>>(None);
        let _reader = AbortOnDrop(tokio::spawn(async move {
            loop {
                // FFmpeg emits FRAME\n without per-frame tags for this output.
                let mut marker = [0u8; 6];
                let mut bytes = vec![0u8; frame_size];
                if reader.read_exact(&mut marker).await.is_err() || marker != *b"FRAME\n"
                    || reader.read_exact(&mut bytes).await.is_err() { break; }
                if raw_tx.send(Some(Arc::new(bytes))).is_err() { break; }
            }
        }));
        let mut requests = key_req.subscribe();
        let mut request_open = true;
        let mut gate = PliGate::default();
        let mut pending = false;
        let mut retry = tokio::time::interval(Duration::from_millis(10));
        retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            first_key_sent.store(false, Ordering::Relaxed);
            let mut frames = raw_rx.clone();
            let mut args = source_args_for_mode(
                ["-probesize", "32", "-analyzeduration", "0", "-f", "yuv4mpegpipe", "-i", "pipe:0"]
                    .into_iter().map(str::to_owned).collect(), profile, VideoMode::Transcode(encoder), probe);
            // Capture already applied sizing and FPS; a second fps filter delays IDR.
            if let Some(i) = args.iter().position(|v| v == "-vf") { args.drain(i..i + 2); }
            let mut child = tokio::process::Command::new(ffmpeg_bin()).args(args)
                .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
                .kill_on_drop(true).spawn().map_err(ffmpeg_spawn_error)?;
            let mut stdin = child.stdin.take().ok_or(VideoError::Failed)?;
            let mut stdout = child.stdout.take().ok_or(VideoError::Failed)?;
            let feed = async {
                stdin.write_all(&header).await.map_err(|_| VideoError::Failed)?;
                loop {
                    let frame = frames.borrow_and_update().clone();
                    if let Some(frame) = frame {
                        stdin.write_all(b"FRAME\n").await.map_err(|_| VideoError::Failed)?;
                        stdin.write_all(&frame).await.map_err(|_| VideoError::Failed)?;
                    }
                    if frames.changed().await.is_err() { return Ok::<(), VideoError>(()); }
                }
            };
            let read = async {
                let mut buffer = Vec::with_capacity(65536);
                let mut chunk = [0u8; 65536];
                loop {
                    let n = tokio::time::timeout(Duration::from_secs(10), stdout.read(&mut chunk))
                        .await.map_err(|_| VideoError::Failed)?.map_err(|_| VideoError::Failed)?;
                    buffer.extend_from_slice(&chunk[..n]);
                    for frame in access_units(&mut buffer, n == 0, generation) {
                        update_encoded_size(source_info, generation, &frame.bytes);
                        let key = frame.key;
                        tx.send(frame).await.map_err(|_| VideoError::Failed)?;
                        if key { first_key_sent.store(true, Ordering::Relaxed); }
                    }
                    if n == 0 { return Ok::<(), VideoError>(()); }
                }
            };
            let encode = async { tokio::try_join!(feed, read).map(|_| ()) };
            tokio::pin!(encode);
            loop {
                tokio::select! {
                    result = &mut encode => return result,
                    changed = requests.changed(), if request_open => {
                        if changed.is_err() { request_open = false; }
                        // Requests before the first IDR are fulfilled by that IDR.
                        else if first_key_sent.load(Ordering::Relaxed) { pending = true; }
                    }
                    _ = retry.tick(), if pending => {
                        if gate.allow(Instant::now(), first_key_sent.load(Ordering::Relaxed)) {
                            pending = false;
                            let mut info = source_info.lock().unwrap_or_else(|e| e.into_inner());
                            if let Some((_, info)) = info.as_mut().filter(|(g, _)| *g == generation) {
                                info.restarts = info.restarts.saturating_add(1);
                                info.pli_restarts = info.pli_restarts.saturating_add(1);
                            }
                            break;
                        }
                    }
                }
            }
            // Reap the encoder; its IO futures leave scope at the end of this iteration.
            // Capture and its latest frame survive.
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
    }.await;
    (result, 0)
}

fn ffmpeg_spawn_error(err: std::io::Error) -> VideoError {
    if err.kind() == std::io::ErrorKind::NotFound { VideoError::FfmpegMissing } else { VideoError::Failed }
}

// Parse only SPS geometry, including cropping, from our H.264 encoder output.
fn encoded_size(bytes: &[u8]) -> Option<(u32, u32)> {
    struct Bits { data: Vec<u8>, bit: usize }
    impl Bits {
        fn read(&mut self, count: usize) -> Option<u32> {
            let mut value = 0;
            for _ in 0..count {
                value = (value << 1) | u32::from((self.data.get(self.bit / 8)? >> (7 - self.bit % 8)) & 1);
                self.bit += 1;
            }
            Some(value)
        }
        fn ue(&mut self) -> Option<u32> {
            let mut zeros = 0;
            while self.read(1)? == 0 { zeros += 1; if zeros > 30 { return None; } }
            Some((1 << zeros) - 1 + self.read(zeros)?)
        }
        fn se(&mut self) -> Option<i32> {
            let n = self.ue()?;
            Some(if n & 1 == 0 { -((n / 2) as i32) } else { (n / 2 + 1) as i32 })
        }
    }
    let start = bytes.windows(4).position(|v| v[..3] == [0, 0, 1] && v[3] & 31 == 7)? + 4;
    let tail = &bytes[start..];
    let end = tail.windows(3).position(|v| v == [0, 0, 1]).unwrap_or(tail.len());
    let mut data = Vec::new();
    let mut zeros = 0;
    for &b in &tail[..end] {
        if zeros >= 2 && b == 3 { zeros = 0; continue; }
        data.push(b);
        zeros = if b == 0 { zeros + 1 } else { 0 };
    }
    let mut b = Bits { data, bit: 0 };
    let profile = b.read(8)?;
    b.read(16)?; b.ue()?;
    let mut chroma = 1;
    if matches!(profile, 100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135) {
        chroma = b.ue()?;
        if chroma > 3 { return None; }
        if chroma == 3 && b.read(1)? == 1 { chroma = 0; }
        b.ue()?; b.ue()?; b.read(1)?;
        if b.read(1)? != 0 {
            for i in 0..if chroma == 3 { 12 } else { 8 } {
                if b.read(1)? == 0 { continue; }
                let (mut last, mut next) = (8i32, 8i32);
                for _ in 0..if i < 6 { 16 } else { 64 } {
                    if next != 0 { next = (last + b.se()?).rem_euclid(256); }
                    if next != 0 { last = next; }
                }
            }
        }
    }
    b.ue()?;
    match b.ue()? {
        0 => { b.ue()?; }
        1 => { b.read(1)?; b.se()?; b.se()?; let count = b.ue()?; if count > 255 { return None; } for _ in 0..count { b.se()?; } }
        2 => {}
        _ => return None,
    }
    b.ue()?; b.read(1)?;
    let width = b.ue()?.checked_add(1)?.checked_mul(16)?;
    let map_height = b.ue()?.checked_add(1)?;
    let frame_only = b.read(1)?;
    let height = map_height.checked_mul(16 * (2 - frame_only))?;
    if frame_only == 0 { b.read(1)?; }
    b.read(1)?;
    let (mut crop_w, mut crop_h) = (0u32, 0u32);
    if b.read(1)? != 0 {
        crop_w = b.ue()?.checked_add(b.ue()?)?;
        crop_h = b.ue()?.checked_add(b.ue()?)?;
    }
    let sub_w = if chroma == 1 || chroma == 2 { 2 } else { 1 };
    let sub_h = if chroma == 1 { 2 } else { 1 };
    let width = width.checked_sub(crop_w.checked_mul(sub_w)?)?;
    let height = height.checked_sub(crop_h.checked_mul(sub_h * (2 - frame_only))?)?;
    (width > 0 && height > 0).then_some((width, height))
}

fn update_encoded_size(
    source_info: &Mutex<Option<(u64, super::media::VideoSourceInfo)>>,
    generation: u64,
    bytes: &[u8],
) {
    if let Some((width, height)) = encoded_size(bytes) {
        if let Some((_, info)) = source_info.lock().unwrap_or_else(|e| e.into_inner())
            .as_mut().filter(|(g, info)| *g == generation && !info.passthrough) {
            info.width = width;
            info.height = height;
        }
    }
}

async fn run_ffmpeg_once(
    source: Source,
    profile: Profile,
    generation: u64,
    allow_loopback: bool,
    mode: VideoMode,
    probe: Option<&VideoProbe>,
    tx: &tokio_mpsc::Sender<VideoFrame>,
    first_key_sent: &AtomicBool,
    key_req: &KeyRequest,
    source_info: &Arc<Mutex<Option<(u64, super::media::VideoSourceInfo)>>>,
) -> (Result<(), VideoError>, u64) {
    if let VideoMode::Transcode(encoder) = mode {
        return run_transcoder(source, profile, generation, allow_loopback, encoder, probe,
            tx, first_key_sent, key_req, source_info).await;
    }
    let mut input = match source::Input::prepare(source, allow_loopback).await {
        Ok(input) => input,
        Err(()) => return (Err(VideoError::Failed), 0u64),
    };
    let args = if input.test {
        vec![
            "-re".into(),
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            format!("testsrc2=size={}x{}:rate={}", profile.width, profile.height, profile.fps),
        ]
    } else {
        std::mem::take(&mut input.args)
    };
    let mut child = match input.spawn_io(source_args_for_mode(args, profile, mode, probe)) {
        Ok(child) => child,
        Err(err) => {
            let code = if err.kind() == std::io::ErrorKind::NotFound {
                VideoError::FfmpegMissing
            } else {
                VideoError::Failed
            };
            return (Err(code), 0u64);
        }
    };
    let Some(mut output) = child.stdout.take() else {
        let _ = child.kill().await;
        let _ = child.wait().await;
        return (Err(VideoError::Failed), 0u64);
    };
    let mut emitted = 0u64;
    let feed = async { input.feed(child.stdin.take()).await.map_err(|_| VideoError::Failed) };
    let read = async {
        let mut buffer = Vec::with_capacity(65536);
        let mut chunk = [0u8; 65536];
        loop {
            let n = tokio::time::timeout(Duration::from_secs(10), output.read(&mut chunk))
                .await
                .map_err(|_| VideoError::Failed)?
                .map_err(|_| VideoError::Failed)?;
            buffer.extend_from_slice(&chunk[..n]);
            for frame in access_units(&mut buffer, n == 0, generation) {
                let key = frame.key;
                tx.send(frame).await.map_err(|_| VideoError::Failed)?;
                if key {
                    first_key_sent.store(true, Ordering::Relaxed);
                }
                emitted += 1u64;
            }
            if n == 0 {
                return Ok::<(), VideoError>(());
            }
        }
    };
    let result = tokio::try_join!(feed, read);
    let _ = child.kill().await;
    let _ = child.wait().await;
    (result.map(|_| ()), emitted)
}

async fn encode(
    source: Source,
    profile: Profile,
    generation: u64,
    allow_loopback: bool,
    tx: &tokio_mpsc::Sender<VideoFrame>,
    source_info: &Arc<Mutex<Option<(u64, super::media::VideoSourceInfo)>>>,
    level: usize,
    restarts: u32,
    pli_restarts: u32,
    first_key_sent: &AtomicBool,
    key_req: &KeyRequest,
) -> Result<(), VideoError> {
    let binary = ffmpeg_bin();
    let encoder = tokio::task::spawn_blocking(move || detect_video_encoder_cached(&binary, cfg!(target_os = "macos")))
        .await
        .map_err(|_| VideoError::Failed)??;
    let passthrough_enabled = video_passthrough_enabled();
    let limits = passthrough_limits_from_env();
    let cache_key = probe_cache_key(&source);
    let (probe, passthrough_blocked) = if passthrough_enabled {
        if let Some(key) = cache_key {
            if let Some(cached) = probe_cache_get(&key) {
                cached
            } else {
                let probed = match source.replay() {
                    Ok(replayed) => probe_source(replayed, allow_loopback).await,
                    Err(()) => None,
                };
                probe_cache_put(key, probed.clone());
                (probed, false)
            }
        } else {
            (None, false)
        }
    } else {
        (None, false)
    };

    let mode = if passthrough_blocked {
        VideoMode::Transcode(encoder)
    } else {
        decide_video_mode_with_limits(probe.as_ref(), profile, encoder, passthrough_enabled, limits)
    };

    *source_info.lock().unwrap_or_else(|e| e.into_inner()) = Some((
        generation,
        resolved_source_info(mode, profile, probe.as_ref(), level, restarts, pli_restarts),
    ));

    if mode == VideoMode::Passthrough {
        let replayed = source.replay().map_err(|_| VideoError::Failed)?;
        let (res, emitted) = run_ffmpeg_once(
            replayed,
            profile,
            generation,
            allow_loopback,
            VideoMode::Passthrough,
            probe.as_ref(),
            tx,
            first_key_sent,
            key_req,
            source_info,
        )
        .await;
        if emitted == 0u64 && !tx.is_closed() && !matches!(res, Err(VideoError::FfmpegMissing)) {
            if let Some(key) = cache_key {
                probe_cache_block_passthrough(&key);
            }
            let fallback_mode = VideoMode::Transcode(encoder);
            *source_info.lock().unwrap_or_else(|e| e.into_inner()) = Some((
                generation,
                resolved_source_info(
                    fallback_mode,
                    profile,
                    probe.as_ref(),
                    level,
                    restarts,
                    pli_restarts,
                ),
            ));
            return run_ffmpeg_once(
                source,
                profile,
                generation,
                allow_loopback,
                fallback_mode,
                probe.as_ref(),
                tx,
                first_key_sent,
                key_req,
                source_info,
            )
            .await
            .0;
        }
        return res;
    }

    run_ffmpeg_once(
        source,
        profile,
        generation,
        allow_loopback,
        mode,
        probe.as_ref(),
        tx,
        first_key_sent,
        key_req,
        source_info,
    )
    .await
    .0
}
pub const DEFAULT_SNAPSHOT_HOLD: Duration = Duration::from_secs(15);
const MAX_STREAM_VIEWERS: usize = 2;
pub const MAX_GOP_BUFFER: usize = MAX_GOP;
const MAX_GOP_FRAMES: usize = 120;

fn parse_snapshot_hold(raw: Option<&str>) -> Duration {
    raw.and_then(|s| s.trim().parse::<u64>().ok())
        .map(|s| Duration::from_secs(s.clamp(1u64, 300u64)))
        .unwrap_or(DEFAULT_SNAPSHOT_HOLD)
}

fn snapshot_hold_from_env() -> Duration {
    parse_snapshot_hold(std::env::var("ZALO_VIDEO_SNAPSHOT_HOLD_SECS").ok().as_deref())
}

#[derive(Default)]
struct ViewerState {
    stream_viewers: usize,
    snapshot_until: Option<Instant>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DecodeTrigger {
    Viewers(usize),
    Snapshot,
}

pub struct Pictures {
    latest: Mutex<Option<VideoPicture>>,
    pub output: tokio::sync::watch::Sender<Option<VideoPicture>>,
    generation: AtomicU64,
    closed: AtomicBool,
    closed_tx: tokio::sync::watch::Sender<bool>,
    pub errors: AtomicU64,
    pub decoded: AtomicU64,
    pub stdout_bytes: AtomicU64,
    pub last_stderr: Mutex<String>,
    pub need_key: AtomicBool,
    pub ffmpeg_missing: AtomicBool,
    pub want_pli: AtomicBool,
    decoding: AtomicBool,
    viewer_state: Mutex<ViewerState>,
    snapshot_hold: Duration,
    wake: tokio::sync::Notify,
    #[cfg(test)]
    pub(crate) active_runners: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    pub(crate) total_spawns: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    pub(crate) gop_pushed: std::sync::atomic::AtomicU64,
}

impl Pictures {
    pub fn new() -> Arc<Self> {
        Self::with_snapshot_hold(snapshot_hold_from_env())
    }

    pub fn with_snapshot_hold(snapshot_hold: Duration) -> Arc<Self> {
        let (output, _) = tokio::sync::watch::channel(None);
        Arc::new(Self {
            latest: Mutex::new(None),
            output,
            generation: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            closed_tx: tokio::sync::watch::channel(false).0,
            errors: AtomicU64::new(0),
            decoded: AtomicU64::new(0),
            stdout_bytes: AtomicU64::new(0),
            last_stderr: Mutex::new(String::new()),
            need_key: AtomicBool::new(false),
            ffmpeg_missing: AtomicBool::new(false),
            want_pli: AtomicBool::new(false),
            decoding: AtomicBool::new(false),
            viewer_state: Mutex::new(ViewerState::default()),
            snapshot_hold: snapshot_hold.max(Duration::from_millis(1)),
            wake: tokio::sync::Notify::new(),
            #[cfg(test)]
            active_runners: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            total_spawns: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            gop_pushed: std::sync::atomic::AtomicU64::new(0),
        })
    }

    pub fn viewer_count(&self) -> usize {
        self.viewer_state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .stream_viewers
    }

    pub fn is_decoding(&self) -> bool {
        self.decoding.load(Ordering::Acquire)
    }

    pub fn touch_snapshot(&self) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        let mut state = self.viewer_state.lock().unwrap_or_else(|e| e.into_inner());
        state.snapshot_until = Some(Instant::now() + self.snapshot_hold);
        drop(state);
        self.wake.notify_one();
    }

    pub fn latest(&self) -> Option<Vec<u8>> {
        if self.closed.load(Ordering::Acquire) {
            return None;
        }
        self.touch_snapshot();
        self.peek_latest()
    }

    pub(crate) fn peek_latest(&self) -> Option<Vec<u8>> {
        if self.closed.load(Ordering::Acquire) {
            return None;
        }
        self.latest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .filter(|p| p.at.elapsed() <= FRESH)
            .map(|p| p.jpeg.as_ref().clone())
    }

    #[cfg(test)]
    pub(crate) fn has_cached_latest(&self) -> bool {
        self.latest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    pub fn clear(&self) {
        let mut latest = self.latest.lock().unwrap_or_else(|e| e.into_inner());
        self.generation.fetch_add(1, Ordering::AcqRel);
        *latest = None;
        self.output.send_replace(None);
        drop(latest);
        self.wake.notify_one();
    }

    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.closed_tx.send_replace(true);
        {
            let mut state = self.viewer_state.lock().unwrap_or_else(|e| e.into_inner());
            state.snapshot_until = None;
        }
        self.clear();
    }

    pub fn subscribe(self: &Arc<Self>) -> Option<VideoViewer> {
        let mut state = self.viewer_state.lock().unwrap_or_else(|e| e.into_inner());
        if self.closed.load(Ordering::Acquire) || state.stream_viewers >= MAX_STREAM_VIEWERS {
            return None;
        }
        state.stream_viewers += 1;
        drop(state);
        let rx = self.output.subscribe();
        let closed_rx = self.closed_tx.subscribe();
        self.wake.notify_one();
        let pictures = Arc::downgrade(self);
        Some(VideoViewer::new(
            rx,
            Some(Box::new(move || {
                // Weak: người xem không giữ Pictures (và Sender) sống sau khi cuộc gọi kết thúc.
                let Some(pictures) = pictures.upgrade() else { return };
                let mut st = pictures
                    .viewer_state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                st.stream_viewers = st.stream_viewers.saturating_sub(1);
                drop(st);
                pictures.wake.notify_one();
            })),
        ).with_closed(closed_rx))
    }

    fn decode_demand(&self, now: Instant) -> Option<DecodeTrigger> {
        if self.closed.load(Ordering::Acquire) {
            return None;
        }
        let mut state = self.viewer_state.lock().unwrap_or_else(|e| e.into_inner());
        if state.stream_viewers > 0 {
            Some(DecodeTrigger::Viewers(state.stream_viewers))
        } else if state.snapshot_until.is_some_and(|until| now < until) {
            Some(DecodeTrigger::Snapshot)
        } else {
            state.snapshot_until = None;
            None
        }
    }

    fn next_sleep_duration(&self, now: Instant, active_decoding: bool) -> Duration {
        if !active_decoding {
            return Duration::from_millis(50);
        }
        let state = self.viewer_state.lock().unwrap_or_else(|e| e.into_inner());
        if state.stream_viewers == 0 {
            if let Some(until) = state.snapshot_until {
                return until
                    .saturating_duration_since(now)
                    .clamp(Duration::from_millis(1), Duration::from_millis(25));
            }
        }
        Duration::from_millis(10)
    }

    fn latest_is_empty_or_stale(&self) -> bool {
        self.latest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_none_or(|p| p.at.elapsed() > FRESH)
    }

    fn publish_if_stale(&self, jpeg: Vec<u8>, generation: u64) {
        let mut latest = self.latest.lock().unwrap_or_else(|e| e.into_inner());
        if self.closed.load(Ordering::Acquire)
            || self.generation.load(Ordering::Acquire) != generation
        {
            return;
        }
        if latest.as_ref().is_none_or(|p| p.at.elapsed() > FRESH) {
            let picture = VideoPicture {
                jpeg: Arc::new(jpeg),
                at: Instant::now(),
            };
            *latest = Some(picture.clone());
            self.output.send_replace(Some(picture));
        }
    }

    fn publish(&self, jpeg: Vec<u8>, generation: u64) {
        let mut latest = self.latest.lock().unwrap_or_else(|e| e.into_inner());
        if self.closed.load(Ordering::Acquire)
            || self.generation.load(Ordering::Acquire) != generation
        {
            return;
        }
        let picture = VideoPicture {
            jpeg: Arc::new(jpeg),
            at: Instant::now(),
        };
        *latest = Some(picture.clone());
        self.output.send_replace(Some(picture));
    }
}

struct GopFrame {
    bytes: Vec<u8>,
    codec: h264::Codec,
}

struct GopBuffer {
    codec: Option<h264::Codec>,
    generation: u64,
    frames: Vec<GopFrame>,
    total_bytes: usize,
    max_bytes: usize,
    truncated: bool,
    last_at: Option<Instant>,
}

impl GopBuffer {
    fn new(max_bytes: usize) -> Self {
        Self {
            codec: None,
            generation: 0,
            frames: Vec::new(),
            total_bytes: 0,
            max_bytes,
            truncated: false,
            last_at: None,
        }
    }

    fn clear(&mut self) {
        self.codec = None;
        self.frames.clear();
        self.total_bytes = 0;
        self.truncated = false;
        self.last_at = None;
    }

    fn push(&mut self, msg: &Msg, now: Instant) -> bool {
        if self.generation != msg.generation {
            self.clear();
            self.generation = msg.generation;
        }
        if msg.key {
            self.clear();
            if msg.bytes.len() > self.max_bytes {
                self.truncated = true;
                return false;
            }
            self.codec = Some(msg.codec);
            self.total_bytes = msg.bytes.len();
            self.frames.push(GopFrame {
                bytes: msg.bytes.clone(),
                codec: msg.codec,
            });
            self.last_at = Some(now);
            return true;
        }
        if self.frames.is_empty() || self.truncated || self.codec != Some(msg.codec) {
            return false;
        }
        if self.frames.len() >= MAX_GOP_FRAMES
            || self.total_bytes.saturating_add(msg.bytes.len()) > self.max_bytes
        {
            self.truncated = true;
            return false;
        }
        self.total_bytes = self.total_bytes.saturating_add(msg.bytes.len());
        self.frames.push(GopFrame {
            bytes: msg.bytes.clone(),
            codec: msg.codec,
        });
        self.last_at = Some(now);
        true
    }

    fn has_fresh(&self, generation: u64, now: Instant) -> bool {
        !self.frames.is_empty()
            && self.generation == generation
            && self
                .last_at
                .is_some_and(|at| now.saturating_duration_since(at) <= FRESH)
    }
}
/// Bộ giải mã LIÊN TỤC: một tiến trình ffmpeg sống suốt cuộc gọi, nhận từng khung H.264/HEVC qua ống và nhả JPEG khi giải mã xong
/// (trước đây mỗi ảnh gọi một ffmpeg phát lại cả GOP, trần 5 ảnh/giây). Khung nào không kịp (hàng đợi đầy) ⇒ bỏ, đòi khung khoá mới.
struct Msg {bytes:Vec<u8>,key:bool,generation:u64,codec:h264::Codec}
const QUEUE:usize=8;
pub struct Decoder {tx:mpsc::SyncSender<Msg>,stop:Arc<AtomicBool>,worker:Option<thread::JoinHandle<()>>,started:bool,pictures:Arc<Pictures>}
struct Running {
    child: tokio::process::Child,
    stdin: tokio::process::ChildStdin,
    codec: h264::Codec,
    generation: u64,
    reader: tokio::task::JoinHandle<()>,
    stderr_task: tokio::task::JoinHandle<()>,
    stdin_frames: u64,
    last_decoded_count: u64,
    stdin_frames_at_last_decode: u64,
    first_unanswered_stdin_at: Option<Instant>,
    last_stall_report: Option<Instant>,
    /// Chẩn đoán: bản sao luồng Annex-B nạp cho ffmpeg (xem `mo_mau_video`), kèm số byte đã ghi.
    mau: Option<(std::fs::File, usize)>,
    #[cfg(test)]
    pictures: Arc<Pictures>,
}
impl Running {
    /// Chép thêm khung vừa nạp vào tệp mẫu (khi đang bật), tối đa `MAU_VIDEO_TOI_DA` byte mỗi bộ giải mã.
    fn ghi_mau(&mut self, bytes: &[u8]) {
        if let Some((file, da_ghi)) = self.mau.as_mut() {
            let n = bytes.len().min(MAU_VIDEO_TOI_DA.saturating_sub(*da_ghi));
            if n > 0 && std::io::Write::write_all(file, &bytes[..n]).is_ok() {
                *da_ghi += n;
            }
        }
    }
    async fn stop(self) {
        let Running {
            mut child,
            stdin,
            reader,
            stderr_task,
            #[cfg(test)]
            pictures,
            ..
        } = self;
        drop(stdin);
        reader.abort();
        stderr_task.abort();
        let _ = child.kill().await;
        let _ = child.wait().await;
        #[cfg(test)]
        pictures.active_runners.fetch_sub(1, Ordering::AcqRel);
    }
}
pub(crate) fn sanitize_ffmpeg_stderr(raw: &str) -> String {
    let mut tokens = Vec::new();
    for tok in raw.split_whitespace() {
        if tok.contains("://") {
            tokens.push("redacted_url".to_owned());
        } else if tok.contains('/') || tok.contains('\\') {
            tokens.push("redacted_path".to_owned());
        } else {
            let digits = tok.strip_prefix('+').unwrap_or(tok);
            if !digits.is_empty()
                && digits.len() >= 9
                && digits.bytes().all(|b| b.is_ascii_digit())
            {
                tokens.push("redacted_num".to_owned());
            } else if tok.len() >= 16 && tok.bytes().all(|b| b.is_ascii_hexdigit()) {
                tokens.push("redacted_hex".to_owned());
            } else {
                let mut clean = String::with_capacity(tok.len());
                let mut prev_underscore = false;
                for c in tok.chars() {
                    let mapped = if c.is_ascii_alphanumeric()
                        || matches!(c, '.' | '_' | ':' | '+' | '-' | '(' | ')')
                    {
                        c
                    } else {
                        '_'
                    };
                    if mapped == '_' {
                        if !prev_underscore && !clean.is_empty() {
                            clean.push('_');
                            prev_underscore = true;
                        }
                    } else {
                        clean.push(mapped);
                        prev_underscore = false;
                    }
                }
                while clean.ends_with('_') {
                    clean.pop();
                }
                if !clean.is_empty() {
                    tokens.push(clean);
                }
            }
        }
    }
    if tokens.is_empty() {
        return "-".to_owned();
    }
    let mut out = tokens.join("_");
    if out.len() > 120 {
        out.truncate(120);
        while out.ends_with('_') {
            out.pop();
        }
        if out.is_empty() {
            return "-".to_owned();
        }
    }
    out
}
/// Tách các JPEG liền nhau (SOI FFD8 … EOI FFD9) khỏi bộ đệm; phần dở dang để lại.
fn split_jpegs(buffer: &mut Vec<u8>) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut incomplete_soi = false;
    while let Some(soi) = buffer[start..]
        .windows(2)
        .position(|w| w == [0xff, 0xd8])
        .map(|n| start + n)
    {
        let Some(eoi) = buffer[soi + 2..]
            .windows(2)
            .position(|w| w == [0xff, 0xd9])
            .map(|n| soi + 2 + n + 2)
        else {
            start = soi;
            incomplete_soi = true;
            break;
        };
        out.push(buffer[soi..eoi].to_vec());
        start = eoi;
        if start >= buffer.len() {
            break;
        }
    }
    if start >= buffer.len() {
        buffer.clear();
    } else if incomplete_soi {
        buffer.drain(..start);
    } else if buffer.last() == Some(&0xff) {
        let keep = buffer.len() - 1;
        buffer.drain(..keep);
    } else {
        buffer.clear();
    }
    out
}
const MAU_VIDEO_TOI_DA: usize = 8 * 1024 * 1024;

/// Chẩn đoán tại chỗ (05/12/2026, bản macOS: bộ giải mã luồng nhận khung mà không ra ảnh, ffmpeg không báo
/// lỗi): khi có tệp đánh dấu `<thư mục dữ liệu>/mau-video/BAT`, mỗi lần khởi động bộ giải mã luồng ghi một
/// tệp `mau-video/<giây>-<nano>.<h264|hevc>` chứa đúng luồng Annex-B đã nạp (≤ 8 MB) để đem thử lại với
/// chính ffmpeg đó. Không có tệp đánh dấu thì không ghi gì. Nằm ngoài `calltrace/` để bộ dọn vết không xoá.
fn mo_mau_video(codec: h264::Codec) -> Option<(std::fs::File, usize)> {
    let goc = std::path::PathBuf::from(std::env::var("ZALO_PC_DATA_DIR").unwrap_or_else(|_| "./data".into())).join("mau-video");
    if !goc.join("BAT").is_file() {
        return None;
    }
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let duoi = match codec { h264::Codec::H264 => "h264", h264::Codec::Hevc => "hevc" };
    let tep = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(goc.join(format!("{}-{:09}.{duoi}", t.as_secs(), t.subsec_nanos())))
        .ok()?;
    Some((tep, 0))
}

fn spawn_decoder(codec: h264::Codec, generation: u64, pictures: Arc<Pictures>) -> Result<Running, ()> {
    let binary = ffmpeg_bin();
    let mut child = tokio::process::Command::new(binary)
        .args(stream_args(codec))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                pictures.ffmpeg_missing.store(true, Ordering::Release);
            }
        })?;
    *pictures
        .last_stderr
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = String::new();
    let stdin = child.stdin.take().ok_or(())?;
    let mut output = child.stdout.take().ok_or(())?;
    let mut stderr = child.stderr.take().ok_or(())?;
    let reader_pictures = Arc::clone(&pictures);
    let stderr_pictures = Arc::clone(&pictures);
    let reader = tokio::spawn(async move {
        let mut buffer = Vec::with_capacity(65536);
        let mut chunk = [0u8; 32768];
        loop {
            let n = match output.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            reader_pictures
                .stdout_bytes
                .fetch_add(n as u64, Ordering::Relaxed);
            buffer.extend_from_slice(&chunk[..n]);
            for jpeg in split_jpegs(&mut buffer) {
                if jpeg.len() > MAX_JPEG {
                    reader_pictures.errors.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                // ffmpeg may emit several JPEGs in one read; wall-clock throttling loses them.
                reader_pictures.decoded.fetch_add(1, Ordering::Relaxed);
                reader_pictures.publish(jpeg, generation);
            }
            if buffer.len() > MAX_JPEG * 2 {
                buffer.clear();
                reader_pictures.errors.fetch_add(1, Ordering::Relaxed);
            }
        }
        reader_pictures.need_key.store(true, Ordering::Release); // ffmpeg thoát/đứt ống ⇒ lần sau phải bắt đầu lại từ khung khoá
    });
    let stderr_task = tokio::spawn(async move {
        let mut buf: Vec<u8> = Vec::with_capacity(1024);
        let mut chunk = [0u8; 1024];
        loop {
            match stderr.read(&mut chunk).await {
                Ok(0) | Err(_) => {
                    let lossy = String::from_utf8_lossy(&buf);
                    let trimmed = lossy.trim();
                    if !trimmed.is_empty() {
                        *stderr_pictures
                            .last_stderr
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = sanitize_ffmpeg_stderr(trimmed);
                    }
                    break;
                }
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    while let Some(pos) = buf.iter().position(|&b| b == b'\n' || b == b'\r') {
                        {
                            let lossy = String::from_utf8_lossy(&buf[..pos]);
                            let trimmed = lossy.trim();
                            if !trimmed.is_empty() {
                                let clean = sanitize_ffmpeg_stderr(trimmed);
                                *stderr_pictures
                                    .last_stderr
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner()) = clean;
                            }
                        }
                        buf.drain(..=pos);
                    }
                    if buf.len() > 4096 {
                        let excess = buf.len() - 2048;
                        buf.drain(..excess);
                    }
                }
            }
        }
    });
    let last_decoded_count = pictures.decoded.load(Ordering::Relaxed);
    #[cfg(test)]
    {
        pictures.active_runners.fetch_add(1, Ordering::AcqRel);
        pictures.total_spawns.fetch_add(1, Ordering::AcqRel);
    }
    Ok(Running {
        child,
        stdin,
        codec,
        generation,
        reader,
        stderr_task,
        stdin_frames: 0u64,
        last_decoded_count,
        stdin_frames_at_last_decode: 0u64,
        first_unanswered_stdin_at: None,
        last_stall_report: None,
        mau: mo_mau_video(codec),
        #[cfg(test)]
        pictures,
    })
}

fn spawn_oneshot(
    bytes: Vec<u8>,
    codec: h264::Codec,
    generation: u64,
    pictures: Arc<Pictures>,
    stop: Arc<AtomicBool>,
) -> (u64, Arc<AtomicBool>, tokio::task::JoinHandle<()>) {
    #[cfg(test)]
    pictures.total_spawns.fetch_add(1, Ordering::AcqRel);
    let one_stop = Arc::new(AtomicBool::new(false));
    let one_stop_task = one_stop.clone();
    let handle = tokio::spawn(async move {
        match decode_with_cancel(bytes, 0, codec, &stop, &one_stop_task).await {
            Ok(jpeg) => pictures.publish_if_stale(jpeg, generation),
            Err(VideoError::FfmpegMissing) => {
                pictures.ffmpeg_missing.store(true, Ordering::Release);
            }
            Err(VideoError::Failed) => {}
        }
    });
    (generation, one_stop, handle)
}

impl Decoder {
    pub fn new(pictures: Arc<Pictures>) -> Result<Self, ()> {
        Self::with_events(pictures, None)
    }

    pub fn with_events(
        pictures: Arc<Pictures>,
        events: Option<tokio_mpsc::UnboundedSender<MediaEvent>>,
    ) -> Result<Self, ()> {
        let (tx, rx) = mpsc::sync_channel::<Msg>(QUEUE);
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let shared = pictures.clone();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| ())?;
        let worker = thread::Builder::new()
            .name("zrs-video".into())
            .spawn(move || {
                runtime.block_on(async move {
                    let mut running: Option<Running> = None;
                    let mut oneshot: Option<(u64, Arc<AtomicBool>, tokio::task::JoinHandle<()>)> =
                        None;
                    let mut gop = GopBuffer::new(MAX_GOP_BUFFER);
                    let mut active_decoding = false;
                    let mut stall_restarts: u64 = 0;
                    let mut last_stall_restart: Option<Instant> = None;

                    while !cancelled.load(Ordering::Acquire) {
                        let cur_gen = shared.generation.load(Ordering::Acquire);
                        if gop.generation != cur_gen {
                            gop.clear();
                            gop.generation = cur_gen;
                        }
                        if running
                            .as_ref()
                            .is_some_and(|r| r.generation != cur_gen || r.reader.is_finished())
                        {
                            if let Some(old) = running.take() {
                                old.stop().await;
                            }
                        }
                        if oneshot
                            .as_ref()
                            .is_some_and(|(g, _, h)| *g != cur_gen || h.is_finished())
                        {
                            if let Some((_, flag, handle)) = oneshot.take() {
                                flag.store(true, Ordering::Release);
                                let _ = handle.await;
                            }
                        }

                        let now = Instant::now();
                        let demand = shared.decode_demand(now);
                        if let Some(trigger) = demand {
                            if !active_decoding {
                                active_decoding = true;
                                shared.decoding.store(true, Ordering::Release);
                                // Cached GOP gives an immediate preview; request a fresh live keyframe too.
                                shared.want_pli.store(true, Ordering::Release);
                                if let Some(tx) = &events {
                                    let event = match trigger {
                                        DecodeTrigger::Viewers(n) => MediaEvent::VideoDecode {
                                            on: true,
                                            viewers: n,
                                            reason: "nguoi_xem",
                                        },
                                        DecodeTrigger::Snapshot => MediaEvent::VideoDecode {
                                            on: true,
                                            viewers: 0,
                                            reason: "chup_mot_lan",
                                        },
                                    };
                                    let _ = tx.send(event);
                                }
                                if gop.has_fresh(cur_gen, now) {
                                    if let (Some(codec), Some(first)) =
                                        (gop.codec, gop.frames.first())
                                    {
                                        if shared.latest_is_empty_or_stale() {
                                            if let Some((_, flag, handle)) = oneshot.take() {
                                                flag.store(true, Ordering::Release);
                                                let _ = handle.await;
                                            }
                                            oneshot = Some(spawn_oneshot(
                                                first.bytes.clone(),
                                                first.codec,
                                                cur_gen,
                                                shared.clone(),
                                                cancelled.clone(),
                                            ));
                                        }
                                        if !gop.truncated {
                                            match spawn_decoder(codec, cur_gen, shared.clone()) {
                                                Ok(mut r) => {
                                                    let mut write_ok = true;
                                                    for frame in &gop.frames {
                                                        r.ghi_mau(&frame.bytes);
                                                        let wrote = tokio::time::timeout(
                                                            Duration::from_millis(500),
                                                            r.stdin.write_all(&frame.bytes),
                                                        )
                                                        .await;
                                                        if !matches!(wrote, Ok(Ok(()))) {
                                                            write_ok = false;
                                                            break;
                                                        }
                                                        if r.stdin_frames == r.stdin_frames_at_last_decode
                                                            && r.first_unanswered_stdin_at.is_none()
                                                        {
                                                            r.first_unanswered_stdin_at = Some(Instant::now());
                                                        }
                                                        r.stdin_frames = r.stdin_frames.saturating_add(1u64);
                                                    }
                                                    if write_ok {
                                                        running = Some(r);
                                                    } else {
                                                        shared
                                                            .errors
                                                            .fetch_add(1, Ordering::Relaxed);
                                                        shared
                                                            .need_key
                                                            .store(true, Ordering::Release);
                                                        shared
                                                            .want_pli
                                                            .store(true, Ordering::Release);
                                                        r.stop().await;
                                                    }
                                                }
                                                Err(()) => {
                                                    shared.errors.fetch_add(1, Ordering::Relaxed);
                                                    shared.need_key.store(true, Ordering::Release);
                                                    shared.want_pli.store(true, Ordering::Release);
                                                }
                                            }
                                        } else {
                                            shared.need_key.store(true, Ordering::Release);
                                            shared.want_pli.store(true, Ordering::Release);
                                        }
                                    }
                                } else {
                                    shared.want_pli.store(true, Ordering::Release);
                                }
                            }
                        } else if active_decoding {
                            active_decoding = false;
                            shared.decoding.store(false, Ordering::Release);
                            if let Some((_, flag, handle)) = oneshot.take() {
                                flag.store(true, Ordering::Release);
                                let _ = handle.await;
                            }
                            if let Some(old) = running.take() {
                                old.stop().await;
                            }
                            if let Some(tx) = &events {
                                let _ = tx.send(MediaEvent::VideoDecode {
                                    on: false,
                                    viewers: 0,
                                    reason: "het_nguoi_xem",
                                });
                            }
                        }

                        if active_decoding {
                            let mut restart_for_stall = false;
                            if let Some(r) = running.as_mut() {
                                let check_now = Instant::now();
                                let cur_decoded = shared.decoded.load(Ordering::Relaxed);
                                if cur_decoded > r.last_decoded_count {
                                    r.last_decoded_count = cur_decoded;
                                    r.stdin_frames_at_last_decode = r.stdin_frames;
                                    r.first_unanswered_stdin_at = None;
                                    r.last_stall_report = None;
                                } else if let Some(since) = r.first_unanswered_stdin_at {
                                    let elapsed = check_now.saturating_duration_since(since);
                                    if elapsed >= Duration::from_secs(2) {
                                        let stall_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
                                        let unanswered = r.stdin_frames.saturating_sub(r.stdin_frames_at_last_decode);
                                        let should_restart = stall_ms >= 4000u64
                                            && unanswered >= 5u64
                                            && last_stall_restart.is_none_or(|t| {
                                                check_now.saturating_duration_since(t) >= Duration::from_secs(6)
                                            });
                                        let should_report = should_restart
                                            || r.last_stall_report.is_none_or(|t| {
                                                check_now.saturating_duration_since(t) >= Duration::from_secs(5)
                                            });
                                        if should_report {
                                            r.last_stall_report = Some(check_now);
                                            if should_restart {
                                                stall_restarts = stall_restarts.saturating_add(1u64);
                                                last_stall_restart = Some(check_now);
                                            }
                                            if let Some(tx) = &events {
                                                let stdout_bytes = shared.stdout_bytes.load(Ordering::Relaxed);
                                                let stderr = shared
                                                    .last_stderr
                                                    .lock()
                                                    .unwrap_or_else(|e| e.into_inner())
                                                    .clone();
                                                let _ = tx.send(MediaEvent::VideoDecodeStall {
                                                    decoded: cur_decoded,
                                                    stdout_bytes,
                                                    stdin_frames: r.stdin_frames,
                                                    stall_ms,
                                                    restarts: stall_restarts,
                                                    stderr,
                                                });
                                            }
                                        }
                                        if should_restart {
                                            restart_for_stall = true;
                                        }
                                    }
                                }
                            }
                            if restart_for_stall {
                                shared.need_key.store(true, Ordering::Release);
                                shared.want_pli.store(true, Ordering::Release);
                                if let Some(old) = running.take() {
                                    old.stop().await;
                                }
                            }
                        }

                        match rx.try_recv() {
                            Ok(msg) => {
                                if msg.generation != cur_gen {
                                    continue;
                                }
                                if gop.push(&msg, Instant::now()) {
                                    #[cfg(test)]
                                    shared.gop_pushed.fetch_add(1, Ordering::Release);
                                }
                                if !active_decoding {
                                    continue;
                                }
                                if running.as_ref().is_some_and(|r| {
                                    r.codec != msg.codec
                                        || r.generation != msg.generation
                                        || r.reader.is_finished()
                                }) {
                                    if let Some(old) = running.take() {
                                        old.stop().await;
                                    }
                                }
                                if running.is_none() {
                                    if !msg.key {
                                        shared.need_key.store(true, Ordering::Release);
                                        continue;
                                    }
                                    if shared.latest_is_empty_or_stale() {
                                        if let Some((_, flag, handle)) = oneshot.take() {
                                            flag.store(true, Ordering::Release);
                                            let _ = handle.await;
                                        }
                                        oneshot = Some(spawn_oneshot(
                                            msg.bytes.clone(),
                                            msg.codec,
                                            msg.generation,
                                            shared.clone(),
                                            cancelled.clone(),
                                        ));
                                    }
                                    match spawn_decoder(msg.codec, msg.generation, shared.clone()) {
                                        Ok(r) => running = Some(r),
                                        Err(()) => {
                                            shared.errors.fetch_add(1, Ordering::Relaxed);
                                            shared.need_key.store(true, Ordering::Release);
                                            continue;
                                        }
                                    }
                                }
                                let r = running.as_mut().unwrap();
                                r.ghi_mau(&msg.bytes);
                                let wrote = tokio::time::timeout(
                                    Duration::from_millis(500),
                                    r.stdin.write_all(&msg.bytes),
                                )
                                .await;
                                if matches!(wrote, Ok(Ok(()))) {
                                    if r.stdin_frames == r.stdin_frames_at_last_decode
                                        && r.first_unanswered_stdin_at.is_none()
                                    {
                                        r.first_unanswered_stdin_at = Some(Instant::now());
                                    }
                                    r.stdin_frames = r.stdin_frames.saturating_add(1u64);
                                } else {
                                    shared.errors.fetch_add(1, Ordering::Relaxed);
                                    shared.need_key.store(true, Ordering::Release);
                                    if let Some(old) = running.take() {
                                        old.stop().await;
                                    }
                                }
                            }
                            Err(mpsc::TryRecvError::Disconnected) => break,
                            Err(mpsc::TryRecvError::Empty) => {
                                let sleep_for =
                                    shared.next_sleep_duration(Instant::now(), active_decoding);
                                tokio::select! {
                                    _ = shared.wake.notified() => {}
                                    _ = tokio::time::sleep(sleep_for) => {}
                                }
                            }
                        }
                    }

                    if let Some((_, flag, handle)) = oneshot.take() {
                        flag.store(true, Ordering::Release);
                        let _ = handle.await;
                    }
                    if let Some(old) = running.take() {
                        old.stop().await;
                    }
                    shared.decoding.store(false, Ordering::Release);
                })
            })
            .map_err(|_| ())?;
        Ok(Self {
            tx,
            stop,
            worker: Some(worker),
            started: false,
            pictures,
        })
    }

    pub fn reset(&mut self) {
        self.started = false;
        self.pictures.clear();
    }
    /// Nhận một khung; false = cần khung khoá mới (chưa bắt đầu, khung quá lớn, hoặc hàng đợi đầy nên đã bỏ khung ⇒ tham chiếu hỏng).
    pub fn frame(&mut self, frame: h264::Frame) -> bool {
        if frame.key {
            self.started = true;
        }
        if !self.started || frame.bytes.len() > MAX_GOP {
            self.started = false;
            return false;
        }
        let msg = Msg {
            bytes: frame.bytes,
            key: frame.key,
            generation: self.pictures.generation.load(Ordering::Acquire),
            codec: frame.codec,
        };
        if self.tx.try_send(msg).is_err() {
            self.started = false;
            return false;
        }
        self.pictures.wake.notify_one();
        true
    }
}
impl Drop for Decoder {fn drop(&mut self){self.stop.store(true,Ordering::Release);self.pictures.close();if let Some(worker)=self.worker.take(){let _=worker.join();}}}

/// Giải mã MỘT khung khoá thành JPEG ngay (ffmpeg một lần): hiện hình đầu tiên tức thì trong lúc tiến trình liên tục còn đang dò luồng (~1 giây).
pub fn decode_args(index:usize,codec:h264::Codec)->Vec<String> {
    ["-hide_banner","-loglevel","error","-nostdin","-threads","1","-filter_threads","1","-max_alloc","33554432",
        "-protocol_whitelist","pipe","-max_pixels","4194304","-f",codec.demuxer(),"-i","pipe:0","-an","-vf"].into_iter().map(str::to_owned)
        .chain([format!("select=eq(n\\,{index}),scale=640:360:force_original_aspect_ratio=decrease,format=yuvj420p")])
        .chain(["-frames:v","1","-q:v","7","-c:v","mjpeg","-threads","1","-f","image2pipe","pipe:1"].into_iter().map(str::to_owned)).collect()
}
async fn decode(bytes:Vec<u8>,index:usize,codec:h264::Codec,stop:&AtomicBool)->Result<Vec<u8>,()> {
    decode_with_cancel(bytes,index,codec,stop,stop).await.map_err(|_|())
}
async fn decode_with_cancel(bytes:Vec<u8>,index:usize,codec:h264::Codec,stop:&AtomicBool,local_stop:&AtomicBool)->Result<Vec<u8>,VideoError> {
    if bytes.is_empty()||bytes.len()>MAX_GOP||index>=60{return Err(VideoError::Failed);}
    let binary=ffmpeg_bin();
    let mut child=tokio::process::Command::new(binary).args(decode_args(index,codec)).stdin(Stdio::piped()).stdout(Stdio::piped())
        .stderr(Stdio::null()).kill_on_drop(true).spawn().map_err(|err|{
            if err.kind()==std::io::ErrorKind::NotFound {VideoError::FfmpegMissing} else {VideoError::Failed}
        })?;
    let mut input=child.stdin.take().ok_or(VideoError::Failed)?;let mut output=child.stdout.take().ok_or(VideoError::Failed)?;
    let operation=async {
        let write=async move{input.write_all(&bytes).await.map_err(|_|VideoError::Failed)?;input.shutdown().await.map_err(|_|VideoError::Failed)?;drop(input);Ok::<_,VideoError>(())};
        let read=async{let mut data=Vec::new();(&mut output).take((MAX_JPEG+1) as u64).read_to_end(&mut data).await.map_err(|_|VideoError::Failed)?;Ok::<_,VideoError>(data)};
        let (_,data)=tokio::try_join!(write,read)?;
        if data.len()>MAX_JPEG||!data.starts_with(&[0xff,0xd8])||!data.ends_with(&[0xff,0xd9]){return Err(VideoError::Failed);}
        if !child.wait().await.map_err(|_|VideoError::Failed)?.success(){return Err(VideoError::Failed);}Ok(data)
    };
    let cancel=async{while !stop.load(Ordering::Acquire)&&!local_stop.load(Ordering::Acquire){tokio::time::sleep(Duration::from_millis(10)).await;}};
    let result=tokio::select! {result=tokio::time::timeout(Duration::from_secs(2),operation)=>result.unwrap_or(Err(VideoError::Failed)),_=cancel=>Err(VideoError::Failed)};
    if result.is_err(){let _=child.kill().await;let _=child.wait().await;}result
}

/// ffmpeg đọc luồng Annex-B từ stdin (chỉ `pipe`), ra JPEG 640×360 liên tiếp; không đệm, giải mã một luồng.
pub fn stream_args(codec:h264::Codec)->Vec<String> {
    // Mức warning: lần đứng hình 05/12 ffmpeg không in gì ở mức error; stderr đã lọc và chỉ giữ dòng cuối.
    ["-hide_banner","-loglevel","warning","-nostdin","-threads","1","-filter_threads","1","-max_alloc","33554432",
        "-fflags","nobuffer","-flags","low_delay","-probesize","4096","-analyzeduration","0",
        "-protocol_whitelist","pipe","-max_pixels","4194304","-flags2","+showall","-f",codec.demuxer(),"-i","pipe:0","-an","-fps_mode","passthrough","-vf",
        "scale=640:360:force_original_aspect_ratio=decrease,format=yuvj420p",
        "-q:v","7","-c:v","mjpeg","-threads","1","-flush_packets","1","-f","image2pipe","pipe:1"].into_iter().map(str::to_owned).collect()
}

#[cfg(test)]
pub fn synthetic()->Vec<u8> {
    // Generated in the isolated builder from lavfi; no image or network input.
    let output=std::process::Command::new("ffmpeg").args(["-hide_banner","-loglevel","error","-threads","1","-filter_threads","1","-f","lavfi","-i","testsrc2=size=64x48:rate=5",
        "-frames:v","4","-c:v","libx264","-threads","1","-preset","ultrafast","-tune","zerolatency","-x264-params","keyint=4:scenecut=0:aud=1","-f","h264","pipe:1"]).output().unwrap();
    assert!(output.status.success(),"synthetic encoder failed");assert!(output.stdout.len()<65536);output.stdout
}
#[cfg(test)]
pub fn synthetic_frames()->Vec<Vec<u8>> {
    let bytes=synthetic();let mut starts=Vec::new();let mut i=0;
    while i+4<bytes.len(){let n=if bytes[i..].starts_with(&[0,0,0,1]){4}else if bytes[i..].starts_with(&[0,0,1]){3}else{i+=1;continue;};
        if bytes[i+n]&31==9{starts.push(i);}i+=n;}
    let frames=starts.iter().enumerate().map(|(k,&at)|bytes[at..starts.get(k+1).copied().unwrap_or(bytes.len())].to_vec()).collect::<Vec<_>>();assert_eq!(frames.len(),4);frames
}
#[cfg(test)]
mod tests {
    use super::*;
    /// Đợi tới khi ảnh mới nhất thỏa điều kiện (giải mã chạy ở luồng riêng).
    fn wait_picture(pictures:&Pictures,mut ok:impl FnMut(&[u8])->bool)->Vec<u8> {
        let start=Instant::now();
        loop {
            if let Some(p)=pictures.latest(){if ok(&p){return p;}}
            assert!(start.elapsed()<Duration::from_secs(8),"không có ảnh giải mã sau 8 giây");
            thread::sleep(Duration::from_millis(20));
        }
    }
    #[test]
    fn persistent_decoder_streams_i_p_frames_to_different_jpegs_with_one_process() {
        let frames=synthetic_frames();let pictures=Pictures::new();let mut decoder=Decoder::new(pictures.clone()).unwrap();
        let viewer=pictures.subscribe().unwrap();
        assert!(!decoder.frame(h264::Frame {key:false,bytes:frames[1].clone(),codec:h264::Codec::H264}),"khung P khi chưa có khung khoá ⇒ đòi khoá");
        assert!(decoder.frame(h264::Frame {key:true,bytes:frames[0].clone(),codec:h264::Codec::H264}));
        let first=wait_picture(&pictures,|p|p.starts_with(&[0xff,0xd8])&&p.ends_with(&[0xff,0xd9]));   // hình đầu tiên đến ngay từ lần giải mã riêng
        assert!(first.len()<MAX_JPEG);
        // Luồng liên tục: lặp GOP 4 khung đủ lâu để ffmpeg dò xong (probe 4 KB) ⇒ ảnh khác ảnh đầu, mọi ảnh là JPEG hợp lệ.
        for _ in 0..12 {for (i,f) in frames.iter().enumerate(){assert!(decoder.frame(h264::Frame {key:i==0,bytes:f.clone(),codec:h264::Codec::H264}));thread::sleep(Duration::from_millis(30));}}
        let last=wait_picture(&pictures,|p|p!=first.as_slice());
        assert_ne!(first,last);assert!(last.starts_with(&[0xff,0xd8])&&last.ends_with(&[0xff,0xd9]));
        assert!(stream_args(h264::Codec::H264).windows(2).any(|p|p==["-protocol_whitelist","pipe"]));
        drop(viewer);
        let a=pictures.subscribe().unwrap();let b=pictures.subscribe().unwrap();assert!(pictures.subscribe().is_none());drop((a,b));
    }
    #[tokio::test]
    async fn one_shot_key_frame_decode_gives_a_jpeg_and_is_pipe_only() {
        let bytes=synthetic();let stop=AtomicBool::new(false);
        let first=decode(bytes.clone(),0,h264::Codec::H264,&stop).await.unwrap();let last=decode(bytes,3,h264::Codec::H264,&stop).await.unwrap();assert_ne!(first,last);
        assert!(decode(b"#EXTM3U\nhttp://127.0.0.1/never".to_vec(),0,h264::Codec::H264,&stop).await.is_err());
        assert!(decode_args(0,h264::Codec::H264).windows(2).any(|p|p==["-protocol_whitelist","pipe"]));
    }
    #[test]
    fn hevc_annexb_fragments_decode_to_jpeg() {
        let output=std::process::Command::new("ffmpeg").args(["-hide_banner","-loglevel","error","-f","lavfi","-i","testsrc2=size=64x48:rate=5",
            "-frames:v","1","-c:v","libx265","-threads","1","-x265-params","pools=none:frame-threads=1:log-level=error","-f","hevc","pipe:1"])
            .output().unwrap();
        assert!(output.status.success());
        let mut receiver=h264::Receiver::default();
        let packets=super::super::wire::packetize_video_frame(&output.stdout);
        assert!(packets.len()>1);
        let now=Instant::now();
        let mut frames=Vec::new();
        for (i,packet) in packets.iter().enumerate() {
            frames.extend(receiver.push(i as u16,9000,i+1==packets.len(),packet,now));
        }
        let [frame]:[h264::Frame;1]=frames.try_into().ok().unwrap();
        assert_eq!(frame.codec,h264::Codec::Hevc);
        assert!(frame.key);
        let pictures=Pictures::new();let _viewer=pictures.subscribe().unwrap();let mut decoder=Decoder::new(pictures.clone()).unwrap();
        assert!(decoder.frame(frame));
        let image=wait_picture(&pictures,|_|true);
        assert!(image.starts_with(&[0xff,0xd8]));
    }
    #[test]
    fn split_jpegs_separates_concatenated_images_and_keeps_the_partial_tail() {
        let mut buf=vec![0xff,0xd8,1,2,0xff,0xd9, 0xff,0xd8,3,0xff,0xd9, 0xff,0xd8,9];
        let got=split_jpegs(&mut buf);
        assert_eq!(got,vec![vec![0xff,0xd8,1,2,0xff,0xd9],vec![0xff,0xd8,3,0xff,0xd9]]);
        assert_eq!(buf,vec![0xff,0xd8,9],"phần dở dang giữ lại chờ đủ");
        buf.extend_from_slice(&[4,0xff,0xd9]);assert_eq!(split_jpegs(&mut buf),vec![vec![0xff,0xd8,9,4,0xff,0xd9]]);assert!(buf.is_empty());
    }
    #[test]
    fn queue_overflow_drops_frames_and_demands_a_new_key_frame() {
        let pictures=Pictures::new();let _viewer=pictures.subscribe().unwrap();let mut decoder=Decoder::new(pictures.clone()).unwrap();
        // Khung rác: ffmpeg không giải mã được nhưng đường ống không được kẹt; nhồi nhanh vượt hàng đợi ⇒ có lúc frame() trả false.
        assert!(decoder.frame(h264::Frame {key:true,bytes:vec![1;1000],codec:h264::Codec::H264}));
        let mut refused=false;
        for _ in 0..2000 {if !decoder.frame(h264::Frame {key:false,bytes:vec![1;1000],codec:h264::Codec::H264}){refused=true;break;}}
        assert!(refused||pictures.need_key.load(Ordering::Acquire)||pictures.errors.load(Ordering::Relaxed)>0,"không có tín hiệu quá tải/hỏng");
        assert!(!decoder.frame(h264::Frame {key:false,bytes:vec![1],codec:h264::Codec::H264}),"sau khi bỏ khung phải đòi khung khoá");
    }
    #[test]
    fn encoder_adaptation_ignores_startup_then_recovers_after_quiet() {
        let mut adapt=Adapt::default();
        let mut previous=Feedback::default();
        for at in [6,8,10,12] {
            let current=Feedback {nack:previous.nack+30,..previous};
            assert_eq!(adapt.sample(previous,current,at),(at==12).then_some(1));
            previous=current;
        }
        assert_eq!(adapt.sample(previous,previous,26),None);
        assert_eq!(adapt.sample(previous,previous,28),Some(0));
    }
    #[test]
    fn adaptation_matches_independent_python_downgrade_backoff_vectors() {
        let vectors:serde_json::Value=serde_json::from_str(include_str!("../../tests/contract/m11-pcm-adapt-vectors.json")).unwrap();
        let mut adapt=Adapt::default();
        let mut previous=Feedback::default();
        for vector in vectors["adapt"].as_array().unwrap() {
            let current=Feedback {nack:previous.nack+vector["nack"].as_u64().unwrap(),..previous};
            assert_eq!(adapt.sample(previous,current,vector["seconds"].as_u64().unwrap()),vector["change"].as_u64().map(|n|n as usize));
            previous=current;
        }
    }
    #[test]
    fn decoder_cancel_reaps_worker_and_gop_is_bounded(){
        let pictures=Pictures::new();let mut decoder=Decoder::new(pictures.clone()).unwrap();
        assert!(decoder.frame(h264::Frame {key:true,bytes:vec![1;h264::MAX_FRAME],codec:h264::Codec::H264}));
        assert!(!decoder.frame(h264::Frame {key:false,bytes:vec![1;MAX_GOP+1],codec:h264::Codec::H264}),"khung quá lớn bị từ chối");
        assert!(!decoder.frame(h264::Frame {key:false,bytes:vec![1],codec:h264::Codec::H264}),"và sau đó phải đợi khung khoá");
        let start=Instant::now();drop(decoder);assert!(start.elapsed()<Duration::from_secs(1));assert!(pictures.latest().is_none());
    }
    #[test]
    fn decoder_reset_stops_idle_persistent_ffmpeg_and_reaps_on_drop(){
        let frames=synthetic_frames();
        let pictures=Pictures::new();
        let _viewer=pictures.subscribe().unwrap();
        let mut decoder=Decoder::new(pictures.clone()).unwrap();
        assert!(decoder.frame(h264::Frame {key:true,bytes:frames[0].clone(),codec:h264::Codec::H264}));
        let start=Instant::now();
        while pictures.active_runners.load(Ordering::Acquire)!=1 {
            assert!(start.elapsed()<Duration::from_secs(5),"persistent ffmpeg did not start");
            thread::sleep(Duration::from_millis(10));
        }
        decoder.reset();
        let stop_start=Instant::now();
        while pictures.active_runners.load(Ordering::Acquire)!=0 {
            assert!(stop_start.elapsed()<Duration::from_secs(2),"reset did not stop idle persistent ffmpeg");
            thread::sleep(Duration::from_millis(10));
        }
        let drop_start=Instant::now();
        drop(decoder);
        assert!(drop_start.elapsed()<Duration::from_secs(1));
        assert!(pictures.latest().is_none());
    }
    #[test]
    fn resolve_ffmpeg_bin_prefers_env_then_existing_candidate_then_default() {
        let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let existing=std::env::temp_dir().join(format!("ralo-test-ffmpeg-{}-{nonce}",std::process::id()));
        let missing=std::env::temp_dir().join(format!("ralo-test-ffmpeg-missing-{}-{nonce}",std::process::id()));
        std::fs::write(&existing,b"stub").unwrap();
        let candidates=[missing,existing.clone()];
        let env_chosen=resolve_ffmpeg_bin(Some(std::ffi::OsString::from("/custom/ffmpeg")),&candidates);
        let cand_chosen=resolve_ffmpeg_bin(Some(std::ffi::OsString::new()),&candidates);
        let none_chosen=resolve_ffmpeg_bin(None,&candidates[..1]);
        let _=std::fs::remove_file(&existing);
        assert_eq!(env_chosen,std::ffi::OsString::from("/custom/ffmpeg"));
        assert_eq!(cand_chosen,existing.as_os_str().to_os_string());
        assert_eq!(none_chosen,std::ffi::OsString::from("ffmpeg"));
    }

    #[test]
    fn source_args_for_libx264_and_videotoolbox_branches() {
        let profile=Profile {width:640,height:360,fps:15,bitrate:80};
        let input=vec!["-re".to_owned(),"-i".to_owned(),"pipe:0".to_owned()];
        let x264=source_args_for(input.clone(),profile,VideoEncoder::Libx264);
        assert!(x264.windows(2).any(|w|w==["-c:v","libx264"]));
        assert!(x264.windows(2).any(|w|w==["-preset","superfast"]));
        assert!(x264.windows(2).any(|w|w==["-sws_flags","fast_bilinear"]));
        assert!(x264.windows(2).any(|w|w==["-tune","zerolatency"]));
        assert!(x264.windows(2).any(|w|w==["-g","45"]));
        assert!(x264.windows(2).any(|w|w==["-keyint_min","22"]));
        assert!(x264.windows(2).any(|w|w==["-sc_threshold","0"]));
        assert!(x264.windows(2).any(|w|w==["-x264-params","aud=1:repeat-headers=1"]));
        assert!(x264.windows(2).any(|w|w==["-bufsize","160k"]));
        assert!(!x264.iter().any(|a|a=="h264_videotoolbox"));

        let vt=source_args_for(input,profile,VideoEncoder::H264VideoToolbox);
        assert!(vt.windows(2).any(|w|w==["-c:v","h264_videotoolbox"]));
        assert!(vt.windows(2).any(|w|w==["-sws_flags","fast_bilinear"]));
        assert!(vt.windows(2).any(|w|w==["-realtime","1"]));
        assert!(vt.windows(2).any(|w|w==["-allow_sw","1"]));
        assert!(vt.windows(2).any(|w|w==["-profile:v","baseline"]));
        assert!(vt.windows(2).any(|w|w==["-level","3.1"]));
        assert!(vt.windows(2).any(|w|w==["-b:v","80k"]));
        assert!(vt.windows(2).any(|w|w==["-maxrate","80k"]));
        assert!(vt.windows(2).any(|w|w==["-bufsize","160k"]));
        assert!(vt.windows(2).any(|w|w==["-g","45"]));
        assert!(vt.windows(2).any(|w|w==["-bf","0"]));
        assert!(vt.windows(2).any(|w|w==["-bsf:v","h264_metadata=aud=insert"]));
        assert_eq!(&vt[vt.len()-3..],["-f","h264","pipe:1"]);
        assert!(!vt.iter().any(|a|a=="libx264"||a=="-x264-params"||a=="-preset"||a=="-tune"));
    }

    #[test]
    fn parse_ffprobe_output_handles_valid_fallback_and_invalid_inputs() {
        let valid=serde_json::json!({
            "streams": [{
                "codec_name": "h264",
                "profile": "Constrained Baseline",
                "has_b_frames": 0,
                "width": 640,
                "height": 360,
                "avg_frame_rate": "30000/1001",
                "r_frame_rate": "30/1",
                "bit_rate": "350000",
                "pix_fmt": "yuv420p"
            }]
        })
        .to_string();
        let parsed=parse_ffprobe_output(valid.as_bytes()).unwrap();
        assert_eq!(parsed.codec_name,"h264");
        assert_eq!(parsed.profile,"Constrained Baseline");
        assert_eq!(parsed.has_b_frames,0);
        assert_eq!(parsed.width,640);
        assert_eq!(parsed.height,360);
        assert!((parsed.fps.unwrap()-29.97002997).abs()<0.01);
        assert_eq!(parsed.bit_rate_kbps,Some(350));
        assert_eq!(parsed.pix_fmt.as_deref(),Some("yuv420p"));

        let fallback=serde_json::json!({
            "streams": [{
                "codec_name": "h264",
                "width": 1280,
                "height": 720,
                "avg_frame_rate": "N/A",
                "r_frame_rate": "15/1",
                "bit_rate": 420000,
                "pix_fmt": " "
            }]
        })
        .to_string();
        let parsed_fb=parse_ffprobe_output(fallback.as_bytes()).unwrap();
        assert_eq!(parsed_fb.profile,"");
        assert_eq!(parsed_fb.has_b_frames,-1);
        assert_eq!(parsed_fb.fps,Some(15.0));
        assert_eq!(parsed_fb.bit_rate_kbps,Some(420));
        assert_eq!(parsed_fb.pix_fmt,None);

        let out_of_range=serde_json::json!({
            "streams": [{
                "codec_name": "h264",
                "width": 640,
                "height": 360,
                "avg_frame_rate": "0/0",
                "r_frame_rate": "240/1",
                "bit_rate": "500"
            }]
        })
        .to_string();
        let parsed_oor=parse_ffprobe_output(out_of_range.as_bytes()).unwrap();
        assert_eq!(parsed_oor.fps,None);
        assert_eq!(parsed_oor.bit_rate_kbps,None);

        assert!(parse_ffprobe_output(b"not-json").is_none());
        assert!(parse_ffprobe_output(br#"{"streams":[]}"#).is_none());
        assert!(parse_ffprobe_output(br#"{"streams":[{"codec_name":"","width":640,"height":360}]}"#).is_none());
        assert!(parse_ffprobe_output(br#"{"streams":[{"codec_name":"h264","width":0,"height":360}]}"#).is_none());
    }

    #[test]
    fn can_passthrough_enforces_codec_profile_bframes_pixfmt_resolution_fps_and_bitrate() {
        let target=Profile {width:640,height:360,fps:15,bitrate:300};
        let base=VideoProbe {
            codec_name:"h264".into(),
            profile:"High".into(),
            has_b_frames:0,
            width:640,
            height:360,
            fps:Some(15.0),
            bit_rate_kbps:Some(300),
            pix_fmt:Some("yuv420p".into()),
        };
        assert!(can_passthrough(&base,target));

        let at_cap=VideoProbe {width:720,height:480,fps:Some(20.0),bit_rate_kbps:Some(600),pix_fmt:Some("yuvj420p".into()),..base.clone()};
        assert!(can_passthrough(&at_cap,target));

        let no_bitrate_or_pixfmt=VideoProbe {bit_rate_kbps:None,pix_fmt:None,profile:"Constrained Baseline".into(),..base.clone()};
        assert!(can_passthrough(&no_bitrate_or_pixfmt,target));

        assert!(!can_passthrough(&VideoProbe {codec_name:"hevc".into(),..base.clone()},target));
        assert!(!can_passthrough(&VideoProbe {profile:"High 10".into(),..base.clone()},target));
        assert!(!can_passthrough(&VideoProbe {pix_fmt:Some("yuv422p".into()),..base.clone()},target));
        assert!(!can_passthrough(&VideoProbe {has_b_frames:1,..base.clone()},target));
        assert!(!can_passthrough(&VideoProbe {has_b_frames:-1,..base.clone()},target));
        assert!(!can_passthrough(&VideoProbe {width:641,..base.clone()},target));
        assert!(!can_passthrough(&VideoProbe {width:722,height:360,..base.clone()},target));
        assert!(!can_passthrough(&VideoProbe {width:640,height:482,..base.clone()},target));
        assert!(!can_passthrough(&VideoProbe {width:720,height:482,..base.clone()},target));
        assert!(!can_passthrough(&VideoProbe {fps:None,..base.clone()},target));
        assert!(!can_passthrough(&VideoProbe {fps:Some(20.1),..base.clone()},target));
        assert!(!can_passthrough(&VideoProbe {bit_rate_kbps:Some(601),..base},target));
    }

    #[test]
    fn source_args_with_probe_covers_passthrough_matched_aspect_and_padded_transcode() {
        let profile=Profile {width:640,height:360,fps:15,bitrate:300};
        let input=vec!["-i".to_owned(),"pipe:0".to_owned()];
        let eligible=VideoProbe {
            codec_name:"h264".into(),
            profile:"Baseline".into(),
            has_b_frames:0,
            width:640,
            height:360,
            fps:Some(15.0),
            bit_rate_kbps:Some(250),
            pix_fmt:Some("yuv420p".into()),
        };

        // Case (a): Passthrough
        let passthrough=source_args_with_probe(input.clone(),profile,VideoEncoder::Libx264,Some(&eligible),true);
        assert!(passthrough.windows(2).any(|w|w==["-c:v","copy"]));
        assert!(passthrough.windows(2).any(|w|w==["-bsf:v","h264_mp4toannexb,h264_metadata=aud=insert"]));
        assert_eq!(&passthrough[passthrough.len()-3..],["-f","h264","pipe:1"]);
        assert!(!passthrough.iter().any(|a|a=="-vf"||a=="-sws_flags"||a=="-filter_threads"||a=="libx264"));

        // Case (b): Transcode with exact dimensions / same aspect ratio
        let exact_bframes=VideoProbe {has_b_frames:2,..eligible.clone()};
        let exact_args=source_args_with_probe(input.clone(),profile,VideoEncoder::Libx264,Some(&exact_bframes),true);
        assert!(exact_args.windows(2).any(|w|w==["-vf","fps=15,format=yuv420p"]));
        assert!(exact_args.windows(2).any(|w|w==["-c:v","libx264"]));

        let same_aspect_low_fps=VideoProbe {width:1280,height:720,fps:Some(15.0),..eligible.clone()};
        let same_aspect_args=source_args_with_probe(input.clone(),profile,VideoEncoder::Libx264,Some(&same_aspect_low_fps),true);
        assert!(same_aspect_args.windows(2).any(|w|w==["-vf","scale=640:360,fps=15,format=yuv420p"]));

        let same_aspect_high_fps=VideoProbe {width:1280,height:720,fps:Some(30.0),..eligible.clone()};
        let same_aspect_drop_first=source_args_with_probe(input.clone(),profile,VideoEncoder::Libx264,Some(&same_aspect_high_fps),true);
        assert!(same_aspect_drop_first.windows(2).any(|w|w==["-vf","fps=15,scale=640:360,format=yuv420p"]));

        // Case (c): Transcode with different aspect ratio or no probe / passthrough disabled
        let diff_aspect=VideoProbe {width:640,height:480,fps:Some(15.0),has_b_frames:2,..eligible.clone()};   // có B-frame ⇒ không truyền thẳng, buộc mã hoá có pad
        let diff_args=source_args_with_probe(input.clone(),profile,VideoEncoder::Libx264,Some(&diff_aspect),true);
        assert!(diff_args.windows(2).any(|w|w==["-vf","scale=640:360:force_original_aspect_ratio=decrease,pad=640:360:(ow-iw)/2:(oh-ih)/2,fps=15,format=yuv420p"]));

        let diff_high_fps=VideoProbe {width:640,height:480,fps:Some(25.0),has_b_frames:2,..eligible.clone()};
        let diff_drop_first=source_args_with_probe(input.clone(),profile,VideoEncoder::Libx264,Some(&diff_high_fps),true);
        assert!(diff_drop_first.windows(2).any(|w|w==["-vf","fps=15,scale=640:360:force_original_aspect_ratio=decrease,pad=640:360:(ow-iw)/2:(oh-ih)/2,format=yuv420p"]));

        let disabled=source_args_with_probe(input.clone(),profile,VideoEncoder::Libx264,Some(&eligible),false);
        assert!(disabled.windows(2).any(|w|w==["-c:v","libx264"]));
        let no_probe=source_args_with_probe(input,profile,VideoEncoder::Libx264,None,true);
        assert!(no_probe.windows(2).any(|w|w==["-vf","pad=w='if(gt(iw,640)+gt(ih,360),ceil(max(iw,ih*640/360)/2)*2,iw)':h='if(gt(iw,640)+gt(ih,360),ceil(max(ih,iw*360/640)/2)*2,ih)':x=(ow-iw)/2:y=(oh-ih)/2,scale='min(640,iw)':'min(360,ih)':force_original_aspect_ratio=decrease:force_divisible_by=2,fps=15,format=yuv420p"]));
    }

    #[test]
    fn parse_passthrough_enabled_handles_default_and_disabled_values() {
        assert!(parse_passthrough_enabled(None));
        assert!(parse_passthrough_enabled(Some("")));
        assert!(parse_passthrough_enabled(Some("1")));
        assert!(parse_passthrough_enabled(Some("true")));
        assert!(!parse_passthrough_enabled(Some("0")));
        assert!(!parse_passthrough_enabled(Some(" off ")));
        assert!(!parse_passthrough_enabled(Some("FALSE")));
        assert!(!parse_passthrough_enabled(Some("No")));
    }

    #[test]
    fn resolve_ffprobe_bin_prefers_override_then_ffmpeg_sibling_then_candidates_then_default() {
        struct CleanupDir(std::path::PathBuf);
        impl Drop for CleanupDir {
            fn drop(&mut self) {
                let _=std::fs::remove_dir_all(&self.0);
            }
        }
        let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let dir=std::env::temp_dir().join(format!("ralo-test-ffprobe-{}-{nonce}",std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let _cleanup=CleanupDir(dir.clone());

        let sibling_ffprobe=dir.join("ffprobe");
        std::fs::write(&sibling_ffprobe,b"stub").unwrap();
        let sibling_ffmpeg=dir.join("ffmpeg");
        let cand_file=dir.join("cand-ffprobe");
        std::fs::write(&cand_file,b"stub").unwrap();
        let missing_cand=dir.join("missing-ffprobe");
        let candidates=[missing_cand.clone(),cand_file.clone()];

        let override_bin=std::ffi::OsString::from("custom-ffprobe");
        assert_eq!(
            resolve_ffprobe_bin(Some(override_bin.clone()),Some(sibling_ffmpeg.clone().into_os_string()),&candidates),
            override_bin
        );
        assert_eq!(
            resolve_ffprobe_bin(Some(std::ffi::OsString::new()),Some(sibling_ffmpeg.into_os_string()),&candidates),
            sibling_ffprobe.clone().into_os_string()
        );
        let no_sibling_ffmpeg=dir.join("sub").join("ffmpeg");
        assert_eq!(
            resolve_ffprobe_bin(None,Some(no_sibling_ffmpeg.into_os_string()),&candidates),
            cand_file.into_os_string()
        );
        assert_eq!(
            resolve_ffprobe_bin(None,None,&[missing_cand]),
            std::ffi::OsString::from("ffprobe")
        );
    }

    #[test]
    fn ffprobe_args_selects_first_video_stream_as_json() {
        let args=ffprobe_args(vec!["-f".to_owned(),"rtsp".to_owned(),"-i".to_owned(),"rtsp://camera.example.invalid:554/s1".to_owned()]);
        assert!(args.windows(2).any(|w|w==["-v","error"]));
        assert!(args.windows(2).any(|w|w==["-analyzeduration","2000000"]));
        assert!(args.windows(2).any(|w|w==["-probesize","500000"]));
        assert!(args.windows(2).any(|w|w==["-select_streams","v:0"]));
        assert!(args.windows(2).any(|w|w==["-show_entries","stream=codec_name,profile,has_b_frames,width,height,avg_frame_rate,r_frame_rate,bit_rate,pix_fmt"]));
        assert!(args.windows(2).any(|w|w==["-of","json"]));
        assert_eq!(&args[args.len()-4..],["-f","rtsp","-i","rtsp://camera.example.invalid:554/s1"]);
    }

    #[test]
    fn probe_cache_keys_only_streaming_schemes_tracks_block_and_bounds_size() {
        assert!(probe_cache_key(&Source::Test).is_none());
        let http_src=Source::Network(reqwest::Url::parse("http://example.invalid/video.mp4").unwrap());
        let https_src=Source::Network(reqwest::Url::parse("https://example.invalid/video.mp4").unwrap());
        assert!(probe_cache_key(&http_src).is_none());
        assert!(probe_cache_key(&https_src).is_none());

        for scheme in ["rtsp","rtsps","rtmp","rtmps"] {
            let url=reqwest::Url::parse(&format!("{scheme}://camera.example.invalid:554/stream")).unwrap();
            assert!(probe_cache_key(&Source::Network(url)).is_some());
        }

        let key=probe_cache_key(&Source::Network(
            reqwest::Url::parse("rtsp://camera.example.invalid:554/unique-probe-cache-test").unwrap(),
        ))
        .unwrap();
        let sample_probe=VideoProbe {
            codec_name:"h264".into(),
            profile:"Baseline".into(),
            has_b_frames:0,
            width:640,
            height:360,
            fps:Some(15.0),
            bit_rate_kbps:Some(200),
            pix_fmt:Some("yuv420p".into()),
        };
        probe_cache_put(key,Some(sample_probe.clone()));
        assert_eq!(probe_cache_get(&key),Some((Some(sample_probe.clone()),false)));
        probe_cache_block_passthrough(&key);
        assert_eq!(probe_cache_get(&key),Some((Some(sample_probe.clone()),true)));

        let mut last_key=[0u8;32];
        for i in 0..(PROBE_CACHE_MAX+5usize) {
            let url=reqwest::Url::parse(&format!("rtsp://camera.example.invalid:554/evict-{i}")).unwrap();
            last_key=probe_cache_key(&Source::Network(url)).unwrap();
            probe_cache_put(last_key,Some(sample_probe.clone()));
        }
        let len=PROBE_CACHE.get().unwrap().lock().unwrap().len();
        assert!(len<=PROBE_CACHE_MAX);
        assert!(probe_cache_get(&last_key).is_some());
    }

    #[test]
    fn parse_and_select_video_encoder_covers_macos_and_linux() {
        let sample=concat!(
            "Encoders:\n",
            " V..... = Video\n",
            " ------\n",
            " A..... aac                  AAC (Advanced Audio Coding)\n",
            " V..    libx264              short-flags-ignored\n",
            " V..... libx264              libx264 H.264 / AVC\n",
            " V....D h264_videotoolbox    VideoToolbox H.264 Encoder\n",
        );
        assert_eq!(parse_encoders_output(sample),(true,true));
        assert_eq!(parse_encoders_output("Encoders:\n A..... libx264 fake\n V....D h264_videotoolbox vt\n"),(false,true));
        assert_eq!(parse_encoders_output("Encoders:\n V..... vp9 VP9\n"),(false,false));

        assert_eq!(select_video_encoder(true,true,false),VideoEncoder::H264VideoToolbox);
        assert_eq!(select_video_encoder(true,false,false),VideoEncoder::H264VideoToolbox);
        assert_eq!(select_video_encoder(false,true,true),VideoEncoder::Libx264);
        assert_eq!(select_video_encoder(false,false,true),VideoEncoder::H264VideoToolbox);
        assert_eq!(select_video_encoder(false,false,false),VideoEncoder::Libx264);
    }

    #[test]
    fn probe_and_cache_video_encoder_detects_missing_and_caches_script() {
        let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let missing=std::env::temp_dir().join(format!("ralo-test-missing-ffmpeg-{}-{nonce}",std::process::id()));
        assert_eq!(detect_video_encoder_cached(missing.as_os_str(),false),Err(VideoError::FfmpegMissing));
        assert_eq!(detect_video_encoder_cached(missing.as_os_str(),false),Err(VideoError::FfmpegMissing));
        assert_eq!(detect_video_encoder_cached(missing.as_os_str(),true),Ok(VideoEncoder::H264VideoToolbox));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            struct Cleanup(Vec<std::path::PathBuf>);
            impl Drop for Cleanup {
                fn drop(&mut self) {
                    for p in &self.0 {let _=std::fs::remove_file(p);}
                }
            }
            let script=std::env::temp_dir().join(format!("ralo-test-probe-ffmpeg-{}-{nonce}.sh",std::process::id()));
            let counter=std::env::temp_dir().join(format!("ralo-test-probe-count-{}-{nonce}",std::process::id()));
            let _cleanup=Cleanup(vec![script.clone(),counter.clone()]);
            let body=format!(
                "#!/bin/sh\nprintf 'hit\\n' >> '{}'\nprintf ' V....D h264_videotoolbox VideoToolbox\\n'\n",
                counter.display()
            );
            std::fs::write(&script,body).unwrap();
            std::fs::set_permissions(&script,std::fs::Permissions::from_mode(0o755)).unwrap();

            assert_eq!(detect_video_encoder_cached(script.as_os_str(),false),Ok(VideoEncoder::H264VideoToolbox));
            assert_eq!(detect_video_encoder_cached(script.as_os_str(),false),Ok(VideoEncoder::H264VideoToolbox));
            let hits=std::fs::read_to_string(&counter).unwrap();
            assert_eq!(hits.lines().count(),1);
        }
    }

    // ---- Tài nguyên (B-cuocgoi): dò bộ mã hoá có trần thời gian; hết giờ kill + wait ----
    #[cfg(target_os = "linux")]
    #[test]
    fn probe_encoders_hang_times_out_kills_and_reaps_the_child() {
        use std::os::unix::fs::PermissionsExt;
        let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let script=std::env::temp_dir().join(format!("ralo-test-probe-hang-{}-{nonce}.sh",std::process::id()));
        let pidfile=std::env::temp_dir().join(format!("ralo-test-probe-hang-{}-{nonce}.pid",std::process::id()));
        std::fs::write(&script,format!("#!/bin/sh\necho $$ > '{}'\nexec sleep 30\n",pidfile.display())).unwrap();
        std::fs::set_permissions(&script,std::fs::Permissions::from_mode(0o755)).unwrap();
        let started=Instant::now();
        let outcome=probe_encoders_within(script.as_os_str(),Duration::from_millis(1500));
        let pid=std::fs::read_to_string(&pidfile).unwrap_or_default().trim().to_owned();
        let _=std::fs::remove_file(&script);let _=std::fs::remove_file(&pidfile);
        assert_eq!(outcome.unwrap_err().kind(),std::io::ErrorKind::TimedOut);
        assert!(started.elapsed()<Duration::from_secs(10),"không được chờ sleep 30");
        assert!(!pid.is_empty(),"script chưa kịp ghi pid");
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists(),"ffmpeg treo phải bị kill và wait (không còn zombie)");
    }

    #[test]
    fn parse_passthrough_max_and_kbps_validate_formats_and_bounds() {
        assert_eq!(parse_passthrough_max(None), None);
        assert_eq!(parse_passthrough_max(Some("")), None);
        assert_eq!(parse_passthrough_max(Some("   ")), None);
        assert_eq!(parse_passthrough_max(Some("1920x1080")), Some((1920, 1080)));
        assert_eq!(parse_passthrough_max(Some(" 1920X1080 ")), Some((1920, 1080)));
        assert_eq!(parse_passthrough_max(Some("2x2")), Some((2, 2)));
        assert_eq!(parse_passthrough_max(Some("4096x4096")), Some((4096, 4096)));
        assert_eq!(parse_passthrough_max(Some("1x1080")), None);
        assert_eq!(parse_passthrough_max(Some("1920x1")), None);
        assert_eq!(parse_passthrough_max(Some("4097x1080")), None);
        assert_eq!(parse_passthrough_max(Some("1920x4097")), None);
        assert_eq!(parse_passthrough_max(Some("1920")), None);
        assert_eq!(parse_passthrough_max(Some("1920x")), None);
        assert_eq!(parse_passthrough_max(Some("x1080")), None);
        assert_eq!(parse_passthrough_max(Some("1920x1080x2")), None);
        assert_eq!(parse_passthrough_max(Some("abcx1080")), None);
        assert_eq!(parse_passthrough_max(Some("-1920x1080")), None);

        assert_eq!(parse_passthrough_max_kbps(None), None);
        assert_eq!(parse_passthrough_max_kbps(Some("")), None);
        assert_eq!(parse_passthrough_max_kbps(Some("   ")), None);
        assert_eq!(parse_passthrough_max_kbps(Some("1")), Some(1));
        assert_eq!(parse_passthrough_max_kbps(Some(" 6000 ")), Some(6000));
        assert_eq!(parse_passthrough_max_kbps(Some("50000")), Some(50_000));
        assert_eq!(parse_passthrough_max_kbps(Some("0")), None);
        assert_eq!(parse_passthrough_max_kbps(Some("50001")), None);
        assert_eq!(parse_passthrough_max_kbps(Some("-100")), None);
        assert_eq!(parse_passthrough_max_kbps(Some("6000k")), None);

        let default_limits = PassthroughLimits::default();
        assert!(!default_limits.is_relaxed());
        assert_eq!(PassthroughLimits::from_env_values(None, None), default_limits);
        assert_eq!(
            PassthroughLimits::from_env_values(Some("bad"), Some("0")),
            default_limits
        );

        let size_only = PassthroughLimits::from_env_values(Some("1920x1080"), None);
        assert!(size_only.is_relaxed());
        assert_eq!(size_only.max_size, Some((1920, 1080)));
        assert_eq!(size_only.max_kbps, None);

        let kbps_only = PassthroughLimits::from_env_values(None, Some("4000"));
        assert!(kbps_only.is_relaxed());
        assert_eq!(kbps_only.max_size, None);
        assert_eq!(kbps_only.max_kbps, Some(4000));
    }

    #[test]
    fn can_passthrough_with_limits_relaxes_1080p_and_keeps_default_and_safety_checks() {
        let target = Profile {
            width: 640,
            height: 360,
            fps: 15,
            bitrate: 300,
        };
        let probe_1080p = VideoProbe {
            codec_name: "h264".into(),
            profile: "High".into(),
            has_b_frames: 0,
            width: 1920,
            height: 1080,
            fps: Some(30.0),
            bit_rate_kbps: Some(4000),
            pix_fmt: Some("yuv420p".into()),
        };

        assert!(!can_passthrough(&probe_1080p, target));
        assert!(!can_passthrough_with_limits(
            &probe_1080p,
            target,
            PassthroughLimits::default()
        ));
        assert_eq!(
            decide_video_mode(Some(&probe_1080p), target, VideoEncoder::Libx264, true),
            VideoMode::Transcode(VideoEncoder::Libx264)
        );

        let size_relaxed = PassthroughLimits::from_env_values(Some("1920x1080"), None);
        assert!(can_passthrough_with_limits(&probe_1080p, target, size_relaxed));
        assert_eq!(
            decide_video_mode_with_limits(
                Some(&probe_1080p),
                target,
                VideoEncoder::Libx264,
                true,
                size_relaxed
            ),
            VideoMode::Passthrough
        );
        assert_eq!(
            decide_video_mode_with_limits(
                Some(&probe_1080p),
                target,
                VideoEncoder::Libx264,
                false,
                size_relaxed
            ),
            VideoMode::Transcode(VideoEncoder::Libx264)
        );

        // Scaled bitrate cap: 600 * (1920*1080)/(640*360) = 600 * 9 = 5400 kbps.
        assert!(can_passthrough_with_limits(
            &VideoProbe {
                bit_rate_kbps: Some(5400),
                ..probe_1080p.clone()
            },
            target,
            size_relaxed
        ));
        assert!(!can_passthrough_with_limits(
            &VideoProbe {
                bit_rate_kbps: Some(5401),
                ..probe_1080p.clone()
            },
            target,
            size_relaxed
        ));
        assert!(!can_passthrough_with_limits(
            &VideoProbe {
                fps: Some(30.1),
                ..probe_1080p.clone()
            },
            target,
            size_relaxed
        ));
        assert!(!can_passthrough_with_limits(
            &VideoProbe {
                width: 1922,
                ..probe_1080p.clone()
            },
            target,
            size_relaxed
        ));
        assert!(!can_passthrough_with_limits(
            &VideoProbe {
                height: 1082,
                ..probe_1080p.clone()
            },
            target,
            size_relaxed
        ));

        let both_relaxed = PassthroughLimits::from_env_values(Some("1920x1080"), Some("8000"));
        assert!(can_passthrough_with_limits(
            &VideoProbe {
                bit_rate_kbps: Some(8000),
                ..probe_1080p.clone()
            },
            target,
            both_relaxed
        ));
        assert!(!can_passthrough_with_limits(
            &VideoProbe {
                bit_rate_kbps: Some(8001),
                ..probe_1080p.clone()
            },
            target,
            both_relaxed
        ));

        let low_explicit_kbps = PassthroughLimits::from_env_values(Some("1920x1080"), Some("400"));
        assert!(can_passthrough_with_limits(
            &VideoProbe {
                bit_rate_kbps: Some(600),
                ..probe_1080p.clone()
            },
            target,
            low_explicit_kbps
        ));

        // Safety checks remain enforced even when limits are relaxed.
        assert!(!can_passthrough_with_limits(
            &VideoProbe {
                codec_name: "hevc".into(),
                ..probe_1080p.clone()
            },
            target,
            both_relaxed
        ));
        assert!(!can_passthrough_with_limits(
            &VideoProbe {
                profile: "High 10".into(),
                ..probe_1080p.clone()
            },
            target,
            both_relaxed
        ));
        assert!(!can_passthrough_with_limits(
            &VideoProbe {
                pix_fmt: Some("yuv422p".into()),
                ..probe_1080p.clone()
            },
            target,
            both_relaxed
        ));
        assert!(!can_passthrough_with_limits(
            &VideoProbe {
                has_b_frames: 1,
                ..probe_1080p.clone()
            },
            target,
            both_relaxed
        ));
        assert!(!can_passthrough_with_limits(
            &VideoProbe {
                width: 1919,
                ..probe_1080p.clone()
            },
            target,
            both_relaxed
        ));
        assert!(!can_passthrough_with_limits(
            &VideoProbe {
                fps: None,
                ..probe_1080p.clone()
            },
            target,
            both_relaxed
        ));
        assert!(!can_passthrough_with_limits(
            &VideoProbe {
                fps: Some(0.0),
                ..probe_1080p
            },
            target,
            both_relaxed
        ));
    }

    #[test]
    fn resolved_source_info_reflects_passthrough_probe_or_transcode_profile() {
        let profile = Profile {
            width: 640,
            height: 360,
            fps: 15,
            bitrate: 300,
        };
        let probe = VideoProbe {
            codec_name: "h264".into(),
            profile: "Main".into(),
            has_b_frames: 0,
            width: 1920,
            height: 1080,
            fps: Some(29.97),
            bit_rate_kbps: Some(4200),
            pix_fmt: Some("yuv420p".into()),
        };

        assert_eq!(
            resolved_source_info(VideoMode::Passthrough, profile, Some(&probe), 0, 0, 0),
            super::super::media::VideoSourceInfo {
                passthrough: true,
                width: 1920,
                height: 1080,
                fps: 30,
                kbps: Some(4200),
                level: 0,
                restarts: 0,
                pli_restarts: 0,
            }
        );
        assert_eq!(
            resolved_source_info(
                VideoMode::Passthrough,
                profile,
                Some(&VideoProbe {
                    fps: None,
                    bit_rate_kbps: None,
                    ..probe.clone()
                }),
                1,
                2,
                1,
            ),
            super::super::media::VideoSourceInfo {
                passthrough: true,
                width: 1920,
                height: 1080,
                fps: 15,
                kbps: None,
                level: 1,
                restarts: 2,
                pli_restarts: 1,
            }
        );
        assert_eq!(
            resolved_source_info(
                VideoMode::Passthrough,
                profile,
                Some(&VideoProbe {
                    fps: Some(200.0),
                    ..probe.clone()
                }),
                0,
                0,
                0,
            ),
            super::super::media::VideoSourceInfo {
                passthrough: true,
                width: 1920,
                height: 1080,
                fps: 120,
                kbps: Some(4200),
                level: 0,
                restarts: 0,
                pli_restarts: 0,
            }
        );
        assert_eq!(
            resolved_source_info(
                VideoMode::Passthrough,
                profile,
                Some(&VideoProbe {
                    fps: Some(0.2),
                    ..probe.clone()
                }),
                0,
                0,
                0,
            ),
            super::super::media::VideoSourceInfo {
                passthrough: true,
                width: 1920,
                height: 1080,
                fps: 1,
                kbps: Some(4200),
                level: 0,
                restarts: 0,
                pli_restarts: 0,
            }
        );

        let expected_transcode = super::super::media::VideoSourceInfo {
            passthrough: false,
            width: 640,
            height: 360,
            fps: 15,
            kbps: Some(300),
            level: 2,
            restarts: 3,
            pli_restarts: 1,
        };
        assert_eq!(
            resolved_source_info(VideoMode::Passthrough, profile, None, 2, 3, 1),
            super::super::media::VideoSourceInfo { width: 0, height: 0, ..expected_transcode }
        );
        assert_eq!(
            resolved_source_info(VideoMode::Transcode(VideoEncoder::Libx264), profile, Some(&probe), 2, 3, 1),
            expected_transcode
        );
        assert_eq!(
            resolved_source_info(VideoMode::Transcode(VideoEncoder::H264VideoToolbox), profile, None, 2, 3, 1),
            super::super::media::VideoSourceInfo { width: 0, height: 0, ..expected_transcode }
        );

        let large_profile = Profile {
            width: 1280,
            height: 720,
            fps: 24,
            bitrate: 900,
        };
        let smaller_probe = VideoProbe {
            width: 640,
            height: 360,
            fps: Some(24.0),
            bit_rate_kbps: Some(500),
            ..probe.clone()
        };
        assert_eq!(
            resolved_source_info(
                VideoMode::Transcode(VideoEncoder::Libx264),
                large_profile,
                Some(&smaller_probe),
                0,
                1,
                1,
            ),
            super::super::media::VideoSourceInfo {
                passthrough: false,
                width: 640,
                height: 360,
                fps: 24,
                kbps: Some(900),
                level: 0,
                restarts: 1,
                pli_restarts: 1,
            }
        );
    }

    #[test]
    fn gop_buffer_replaces_on_keyframe_and_enforces_byte_cap() {
        let mut gop = GopBuffer::new(100);
        let now = Instant::now();

        assert!(!gop.push(
            &Msg {
                bytes: vec![1; 10],
                key: false,
                generation: 0,
                codec: h264::Codec::H264,
            },
            now,
        ));
        assert!(gop.frames.is_empty());

        assert!(gop.push(
            &Msg {
                bytes: vec![2; 40],
                key: true,
                generation: 0,
                codec: h264::Codec::H264,
            },
            now,
        ));
        assert_eq!(gop.frames.len(), 1);
        assert_eq!(gop.total_bytes, 40);
        assert!(gop.has_fresh(0, now));

        assert!(gop.push(
            &Msg {
                bytes: vec![3; 30],
                key: false,
                generation: 0,
                codec: h264::Codec::H264,
            },
            now,
        ));
        assert_eq!(gop.frames.len(), 2);
        assert_eq!(gop.total_bytes, 70);

        assert!(!gop.push(
            &Msg {
                bytes: vec![4; 10],
                key: false,
                generation: 0,
                codec: h264::Codec::Hevc,
            },
            now,
        ));
        assert!(!gop.truncated);
        assert_eq!(gop.frames.len(), 2);

        assert!(!gop.push(
            &Msg {
                bytes: vec![5; 40],
                key: false,
                generation: 0,
                codec: h264::Codec::H264,
            },
            now,
        ));
        assert!(gop.truncated);
        assert_eq!(gop.frames.len(), 2);

        assert!(!gop.push(
            &Msg {
                bytes: vec![6; 5],
                key: false,
                generation: 0,
                codec: h264::Codec::H264,
            },
            now,
        ));

        assert!(gop.push(
            &Msg {
                bytes: vec![7; 25],
                key: true,
                generation: 0,
                codec: h264::Codec::H264,
            },
            now,
        ));
        assert!(!gop.truncated);
        assert_eq!(gop.frames.len(), 1);
        assert_eq!(gop.total_bytes, 25);
        assert!(gop.has_fresh(0, now + FRESH));
        assert!(!gop.has_fresh(0, now + FRESH + Duration::from_millis(1)));
        assert!(!gop.has_fresh(1, now));

        assert!(!gop.push(
            &Msg {
                bytes: vec![8; 101],
                key: true,
                generation: 0,
                codec: h264::Codec::H264,
            },
            now,
        ));
        assert!(gop.truncated);
        assert!(gop.frames.is_empty());

        let mut capped = GopBuffer::new(10_000);
        assert!(capped.push(
            &Msg {
                bytes: vec![9; 4],
                key: true,
                generation: 0,
                codec: h264::Codec::H264,
            },
            now,
        ));
        for _ in 1..MAX_GOP_FRAMES {
            assert!(capped.push(
                &Msg {
                    bytes: vec![9; 4],
                    key: false,
                    generation: 0,
                    codec: h264::Codec::H264,
                },
                now,
            ));
        }
        assert!(!capped.push(
            &Msg {
                bytes: vec![9; 4],
                key: false,
                generation: 0,
                codec: h264::Codec::H264,
            },
            now,
        ));
        assert!(capped.truncated);
    }

    #[test]
    fn no_viewers_spawns_zero_ffmpeg_processes_and_buffers_gop() {
        let frames = synthetic_frames();
        let pictures = Pictures::new();
        let (ev_tx, mut ev_rx) = tokio_mpsc::unbounded_channel();
        let mut decoder = Decoder::with_events(pictures.clone(), Some(ev_tx)).unwrap();

        for (i, f) in frames.iter().enumerate() {
            assert!(decoder.frame(h264::Frame {
                key: i == 0,
                bytes: f.clone(),
                codec: h264::Codec::H264,
            }));
        }
        thread::sleep(Duration::from_millis(150));

        assert_eq!(pictures.viewer_count(), 0);
        assert!(!pictures.is_decoding());
        assert_eq!(pictures.total_spawns.load(Ordering::Acquire), 0);
        assert_eq!(pictures.active_runners.load(Ordering::Acquire), 0);
        assert!(!pictures.has_cached_latest());
        assert!(pictures.peek_latest().is_none());
        assert!(ev_rx.try_recv().is_err());
    }

    #[test]
    fn stream_viewer_drop_guard_toggles_decoder_keeps_last_frame_and_fast_replays_gop() {
        let frames = synthetic_frames();
        let pictures = Pictures::new();
        let (ev_tx, mut ev_rx) = tokio_mpsc::unbounded_channel();
        let mut decoder = Decoder::with_events(pictures.clone(), Some(ev_tx)).unwrap();

        for (i, f) in frames.iter().enumerate() {
            assert!(decoder.frame(h264::Frame {
                key: i == 0,
                bytes: f.clone(),
                codec: h264::Codec::H264,
            }));
        }
        thread::sleep(Duration::from_millis(80));
        assert_eq!(pictures.total_spawns.load(Ordering::Acquire), 0);
        assert!(!pictures.is_decoding());

        let mut viewer = pictures.subscribe().unwrap();
        assert_eq!(pictures.viewer_count(), 1);

        let start = Instant::now();
        let first_jpeg = loop {
            if let Some(jpeg) = pictures.peek_latest() {
                if jpeg.starts_with(&[0xff, 0xd8]) && jpeg.ends_with(&[0xff, 0xd9]) {
                    break jpeg;
                }
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "fast GOP replay did not produce JPEG"
            );
            thread::sleep(Duration::from_millis(20));
        };
        assert!(pictures.is_decoding());
        assert!(pictures.total_spawns.load(Ordering::Acquire) >= 1);
        assert!(viewer.borrow_and_update().is_some());
        assert_eq!(
            ev_rx.try_recv().ok(),
            Some(MediaEvent::VideoDecode {
                on: true,
                viewers: 1,
                reason: "nguoi_xem",
            })
        );

        drop(viewer);
        assert_eq!(pictures.viewer_count(), 0);

        let stop_start = Instant::now();
        while pictures.is_decoding() || pictures.active_runners.load(Ordering::Acquire) != 0 {
            assert!(
                stop_start.elapsed() < Duration::from_secs(3),
                "decoder did not stop after viewer drop"
            );
            thread::sleep(Duration::from_millis(10));
        }

        let mut saw_off = false;
        let ev_wait = Instant::now();
        while !saw_off && ev_wait.elapsed() < Duration::from_secs(1) {
            match ev_rx.try_recv() {
                Ok(ev) => {
                    if ev
                        == (MediaEvent::VideoDecode {
                            on: false,
                            viewers: 0,
                            reason: "het_nguoi_xem",
                        })
                    {
                        saw_off = true;
                    }
                }
                Err(tokio_mpsc::error::TryRecvError::Empty) => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(tokio_mpsc::error::TryRecvError::Disconnected) => break,
            }
        }
        assert!(saw_off);
        assert!(pictures.has_cached_latest());
        assert_eq!(
            pictures.peek_latest().as_deref(),
            Some(first_jpeg.as_slice())
        );
    }

    #[tokio::test]
    async fn viewer_wakes_with_closed_when_pictures_closed_while_arc_alive_and_decoder_stops() {
        let frames = synthetic_frames();
        let pictures = Pictures::new();
        let mut decoder = Decoder::new(pictures.clone()).unwrap();
        for (i, f) in frames.iter().enumerate() {
            assert!(decoder.frame(h264::Frame {
                key: i == 0,
                bytes: f.clone(),
                codec: h264::Codec::H264,
            }));
        }
        let mut viewer = pictures.subscribe().unwrap();
        assert_eq!(pictures.viewer_count(), 1);
        let start = Instant::now();
        loop {
            let has_picture = viewer.borrow_and_update().is_some();
            if has_picture {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "no picture decoded for viewer");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(!viewer.is_closed());

        // `pictures` (Arc) vẫn sống: Sender không bị drop, chỉ tín hiệu đóng mới đánh thức người xem.
        let waiter = tokio::spawn(async move {
            loop {
                if viewer.changed().await.is_err() {
                    break;
                }
            }
            viewer
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        let closed_at = Instant::now();
        pictures.close();
        let viewer = tokio::time::timeout(Duration::from_secs(1), waiter)
            .await
            .expect("viewer.changed() must end after Pictures::close")
            .unwrap();
        assert!(closed_at.elapsed() < Duration::from_secs(1));
        assert!(viewer.is_closed());
        assert!(pictures.subscribe().is_none());

        drop(viewer);
        assert_eq!(pictures.viewer_count(), 0);
        let stop_start = Instant::now();
        while pictures.is_decoding() || pictures.active_runners.load(Ordering::Acquire) != 0 {
            assert!(
                stop_start.elapsed() < Duration::from_secs(3),
                "ffmpeg decoder did not stop after Pictures::close"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tokio::task::spawn_blocking(move || drop(decoder)).await.unwrap();
        assert!(pictures.peek_latest().is_none());
    }

    #[test]
    fn snapshot_hold_window_keeps_decoder_running_for_t_seconds_then_stops() {
        let frames = synthetic_frames();
        let pictures = Pictures::with_snapshot_hold(Duration::from_millis(450));
        let (ev_tx, mut ev_rx) = tokio_mpsc::unbounded_channel();
        let mut decoder = Decoder::with_events(pictures.clone(), Some(ev_tx)).unwrap();

        for (i, f) in frames.iter().enumerate() {
            assert!(decoder.frame(h264::Frame {
                key: i == 0,
                bytes: f.clone(),
                codec: h264::Codec::H264,
            }));
        }
        thread::sleep(Duration::from_millis(80));
        assert_eq!(pictures.total_spawns.load(Ordering::Acquire), 0);

        let trigger_at = Instant::now();
        assert!(pictures.latest().is_none());

        let start = Instant::now();
        let first_ev = loop {
            match ev_rx.try_recv() {
                Ok(ev) => break ev,
                Err(tokio_mpsc::error::TryRecvError::Empty) => {
                    assert!(
                        start.elapsed() < Duration::from_secs(2),
                        "snapshot did not start decoder"
                    );
                    thread::sleep(Duration::from_millis(5));
                }
                Err(tokio_mpsc::error::TryRecvError::Disconnected) => {
                    panic!("event channel closed before snapshot start")
                }
            }
        };
        assert_eq!(
            first_ev,
            MediaEvent::VideoDecode {
                on: true,
                viewers: 0,
                reason: "chup_mot_lan",
            }
        );

        let stop_start = Instant::now();
        while pictures.is_decoding() || pictures.active_runners.load(Ordering::Acquire) != 0 {
            assert!(
                stop_start.elapsed() < Duration::from_secs(3),
                "snapshot hold window did not stop decoder"
            );
            thread::sleep(Duration::from_millis(10));
        }
        assert!(trigger_at.elapsed() >= Duration::from_millis(400));
        assert!(pictures.total_spawns.load(Ordering::Acquire) >= 1);

        let mut saw_off = false;
        let ev_wait = Instant::now();
        while !saw_off && ev_wait.elapsed() < Duration::from_secs(1) {
            match ev_rx.try_recv() {
                Ok(ev) => {
                    if ev
                        == (MediaEvent::VideoDecode {
                            on: false,
                            viewers: 0,
                            reason: "het_nguoi_xem",
                        })
                    {
                        saw_off = true;
                    }
                }
                Err(tokio_mpsc::error::TryRecvError::Empty) => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(tokio_mpsc::error::TryRecvError::Disconnected) => break,
            }
        }
        assert!(saw_off);
    }

    #[test]
    fn parse_snapshot_hold_validates_defaults_and_clamps() {
        assert_eq!(parse_snapshot_hold(None), DEFAULT_SNAPSHOT_HOLD);
        assert_eq!(parse_snapshot_hold(Some("")), DEFAULT_SNAPSHOT_HOLD);
        assert_eq!(parse_snapshot_hold(Some("   ")), DEFAULT_SNAPSHOT_HOLD);
        assert_eq!(parse_snapshot_hold(Some("abc")), DEFAULT_SNAPSHOT_HOLD);
        assert_eq!(parse_snapshot_hold(Some("-5")), DEFAULT_SNAPSHOT_HOLD);
        assert_eq!(parse_snapshot_hold(Some("0")), Duration::from_secs(1));
        assert_eq!(parse_snapshot_hold(Some(" 42 ")), Duration::from_secs(42));
        assert_eq!(parse_snapshot_hold(Some("999")), Duration::from_secs(300));
        assert_eq!(parse_snapshot_hold(Some("1")), Duration::from_secs(1));
        assert_eq!(parse_snapshot_hold(Some("300")), Duration::from_secs(300));
    }

    #[test]
    fn stream_args_uses_low_latency_flags_for_h264_and_hevc() {
        for codec in [h264::Codec::H264, h264::Codec::Hevc] {
            let args = stream_args(codec);
            assert!(args.windows(2).any(|w| w == ["-fps_mode", "passthrough"]));
            // Đo trên Mac 05/12 (ffmpeg 7.1.1, luồng 720×1280 nạp 15 khung/giây): không có cờ này ảnh ra trễ ~30 khung và
            // mất ~40% khung (45/75); có cờ: trễ ~2–4 khung, 73–74/75.
            assert!(args.windows(2).any(|w| w == ["-flags2", "+showall"]));
            assert!(args.windows(2).any(|w| w == ["-analyzeduration", "0"]));
            assert!(args.windows(2).any(|w| w == ["-fflags", "nobuffer"]));
            assert!(args.windows(2).any(|w| w == ["-flush_packets", "1"]));
            assert!(args.windows(2).any(|w| w == ["-protocol_whitelist", "pipe"]));
            assert!(!args.iter().any(|a| a == "nobuffer+discardcorrupt"));
        }
    }

    #[test]
    fn source_args_for_mode_flushes_packets_before_h264_pipe_in_all_branches() {
        let profile = Profile {
            width: 640,
            height: 360,
            fps: 15,
            bitrate: 300,
        };
        let input = vec!["-i".to_owned(), "pipe:0".to_owned()];
        for mode in [
            VideoMode::Passthrough,
            VideoMode::Transcode(VideoEncoder::Libx264),
            VideoMode::Transcode(VideoEncoder::H264VideoToolbox),
        ] {
            let args = source_args_for_mode(input.clone(), profile, mode, None);
            let flush_pos = args
                .windows(2)
                .position(|w| w == ["-flush_packets", "1"])
                .expect("missing -flush_packets 1");
            assert_eq!(flush_pos + 2, args.len() - 3);
            assert_eq!(&args[args.len() - 3..], ["-f", "h264", "pipe:1"]);
        }
    }

    #[test]
    fn split_jpegs_handles_split_markers_multiple_frames_and_trailing_garbage() {
        // SOI split across chunks with leading garbage
        let mut buf = vec![1, 2, 3, 0xff];
        assert!(split_jpegs(&mut buf).is_empty());
        assert_eq!(buf, vec![0xff]);
        buf.extend_from_slice(&[0xd8, 5, 0xff, 0xd9]);
        assert_eq!(split_jpegs(&mut buf), vec![vec![0xff, 0xd8, 5, 0xff, 0xd9]]);
        assert!(buf.is_empty());

        // Garbage without 0xff at tail is cleared completely
        let mut garbage = vec![1, 2, 3, 4];
        assert!(split_jpegs(&mut garbage).is_empty());
        assert!(garbage.is_empty());

        // EOI split across chunks followed by a complete JPEG
        let mut eoi_split = vec![0xff, 0xd8, 7, 0xff];
        assert!(split_jpegs(&mut eoi_split).is_empty());
        assert_eq!(eoi_split, vec![0xff, 0xd8, 7, 0xff]);
        eoi_split.extend_from_slice(&[0xd9, 0xff, 0xd8, 8, 0xff, 0xd9, 9, 10]);
        assert_eq!(
            split_jpegs(&mut eoi_split),
            vec![
                vec![0xff, 0xd8, 7, 0xff, 0xd9],
                vec![0xff, 0xd8, 8, 0xff, 0xd9],
            ]
        );
        assert!(eoi_split.is_empty());

        // Complete JPEG followed by garbage ending in 0xff keeps only the single 0xff
        let mut trailing_ff = vec![1, 2, 0xff, 0xd8, 3, 0xff, 0xd9, 4, 0xff];
        assert_eq!(
            split_jpegs(&mut trailing_ff),
            vec![vec![0xff, 0xd8, 3, 0xff, 0xd9]]
        );
        assert_eq!(trailing_ff, vec![0xff]);
    }

    #[test]
    fn sanitize_ffmpeg_stderr_redacts_sensitive_tokens_and_bounds_output() {
        let is_safe_charset = |s: &str| {
            !s.is_empty()
                && s.len() <= 120
                && s.bytes().all(|b| {
                    b.is_ascii_alphanumeric()
                        || matches!(b, b'.' | b'_' | b':' | b',' | b'-' | b'+' | b'(' | b')')
                })
        };

        let line = concat!(
            "[h264 @ 0x7f12] error reading https://user:pass@example.com/live/stream?k=1 ",
            "from /Users/alice/clip.mp4 and C:\\Users\\alice\\clip.mp4 ",
            "call 123456789 +84901234567 hash 0123456789abcdef"
        );
        let out = sanitize_ffmpeg_stderr(line);
        assert!(is_safe_charset(&out));
        assert!(!out.contains("example.com"));
        assert!(!out.contains("alice"));
        assert!(!out.contains("123456789"));
        assert!(!out.contains("84901234567"));
        assert!(!out.contains("0123456789abcdef"));

        let url_only = sanitize_ffmpeg_stderr("https://secret.example.org/a/b");
        assert_eq!(url_only, "redacted_url");
        assert!(is_safe_charset(&url_only));

        let unix_path = sanitize_ffmpeg_stderr("/Users/alice/Movies/video.mp4");
        assert_eq!(unix_path, "redacted_path");
        assert!(is_safe_charset(&unix_path));

        let win_path = sanitize_ffmpeg_stderr(r"C:\Users\alice\clip.mp4");
        assert_eq!(win_path, "redacted_path");
        assert!(is_safe_charset(&win_path));

        let num_only = sanitize_ffmpeg_stderr("123456789 +84901234567");
        assert_eq!(num_only, "redacted_num_redacted_num");
        assert!(is_safe_charset(&num_only));

        let hex_only = sanitize_ffmpeg_stderr("0123456789abcdef");
        assert_eq!(hex_only, "redacted_hex");
        assert!(is_safe_charset(&hex_only));

        let long_input = "codec_error ".repeat(30);
        let bounded = sanitize_ffmpeg_stderr(&long_input);
        assert!(is_safe_charset(&bounded));
        assert!(bounded.len() <= 120);

        assert_eq!(sanitize_ffmpeg_stderr(""), "-");
        assert_eq!(sanitize_ffmpeg_stderr("   \t\n  "), "-");
        assert_eq!(sanitize_ffmpeg_stderr("??? @@@"), "-");
    }

    #[test]
    fn source_args_default_720p24_900k_uses_3s_gop_and_2x_bufsize_for_both_encoders() {
        let profile = Profile::from_settings(&serde_json::json!({})).unwrap();
        let input = vec!["-re".to_owned(), "-i".to_owned(), "pipe:0".to_owned()];

        let x264 = source_args_for(input.clone(), profile, VideoEncoder::Libx264);
        assert!(x264.windows(2).any(|w| w == ["-preset", "superfast"]));
        assert!(x264.windows(2).any(|w| w == ["-b:v", "900k"]));
        assert!(x264.windows(2).any(|w| w == ["-maxrate", "900k"]));
        assert!(x264.windows(2).any(|w| w == ["-bufsize", "1800k"]));
        assert!(x264.windows(2).any(|w| w == ["-g", "72"]));
        assert!(x264.windows(2).any(|w| w == ["-keyint_min", "36"]));

        let vt = source_args_for(input, profile, VideoEncoder::H264VideoToolbox);
        assert!(vt.windows(2).any(|w| w == ["-b:v", "900k"]));
        assert!(vt.windows(2).any(|w| w == ["-maxrate", "900k"]));
        assert!(vt.windows(2).any(|w| w == ["-bufsize", "1800k"]));
        assert!(vt.windows(2).any(|w| w == ["-g", "72"]));
        assert!(!vt.iter().any(|a| a == "-forced-idr"));
    }

    #[test]
    fn profile_from_settings_uses_new_defaults_and_allows_bitrate_up_to_2000() {
        let defaults = Profile::from_settings(&serde_json::json!({})).unwrap();
        assert_eq!(
            defaults,
            Profile {
                width: 1280,
                height: 720,
                fps: 24,
                bitrate: 900,
            }
        );

        let max_kbps = Profile::from_settings(&serde_json::json!({
            "video": { "bitrate_kbps": 2000 }
        }))
        .unwrap();
        assert_eq!(max_kbps.bitrate, 2000);

        let min_kbps = Profile::from_settings(&serde_json::json!({
            "video": { "bitrate_kbps": 50 }
        }))
        .unwrap();
        assert_eq!(min_kbps.bitrate, 50);

        assert!(Profile::from_settings(&serde_json::json!({
            "video": { "bitrate_kbps": 2001 }
        }))
        .is_err());
        assert!(Profile::from_settings(&serde_json::json!({
            "video": { "bitrate_kbps": 49 }
        }))
        .is_err());
    }

    #[test]
    fn profile_scaled_matches_adaptive_degradation_ladder() {
        let base = Profile {
            width: 1280,
            height: 720,
            fps: 24,
            bitrate: 900,
        };
        assert_eq!(
            base.scaled(0),
            Profile {
                width: 1280,
                height: 720,
                fps: 24,
                bitrate: 900,
            }
        );
        assert_eq!(
            base.scaled(1),
            Profile {
                width: 960,
                height: 540,
                fps: 24,
                bitrate: 700,
            }
        );
        assert_eq!(
            base.scaled(2),
            Profile {
                width: 640,
                height: 360,
                fps: 24,
                bitrate: 500,
            }
        );
        assert_eq!(
            base.scaled(3),
            Profile {
                width: 640,
                height: 360,
                fps: 15,
                bitrate: 300,
            }
        );
        assert_eq!(base.scaled(4), base.scaled(3));
    }

    #[test]
    fn adapt_steps_down_across_all_four_levels_and_recovers() {
        let mut adapt = Adapt::default();
        let mut previous = Feedback::default();
        let mut step_bad = |at: u64| {
            let current = Feedback {
                nack: previous.nack + 30,
                ..previous
            };
            let res = adapt.sample(previous, current, at);
            previous = current;
            res
        };

        // 0 -> 1
        assert_eq!(step_bad(10), None);
        assert_eq!(step_bad(12), Some(1));
        // 1 -> 2
        assert_eq!(step_bad(14), None);
        assert_eq!(step_bad(18), Some(2));
        // 2 -> 3
        assert_eq!(step_bad(20), None);
        assert_eq!(step_bad(24), Some(3));
        // Cannot step past level 3
        assert_eq!(step_bad(26), None);
        assert_eq!(step_bad(30), None);

        // Recover 3 -> 2 -> 1 -> 0 after quiet >= 15s and age >= 15s per step
        assert_eq!(adapt.sample(previous, previous, 44), None);
        assert_eq!(adapt.sample(previous, previous, 45), Some(2));
        assert_eq!(adapt.sample(previous, previous, 59), None);
        assert_eq!(adapt.sample(previous, previous, 60), Some(1));
        assert_eq!(adapt.sample(previous, previous, 75), Some(0));
    }

    #[test]
    fn build_video_filter_without_probe_only_pads_oversized_sources() {
        let profile = Profile {
            width: 1280,
            height: 720,
            fps: 24,
            bitrate: 900,
        };
        let expected = "pad=w='if(gt(iw,1280)+gt(ih,720),ceil(max(iw,ih*1280/720)/2)*2,iw)':h='if(gt(iw,1280)+gt(ih,720),ceil(max(ih,iw*720/1280)/2)*2,ih)':x=(ow-iw)/2:y=(oh-ih)/2,scale='min(1280,iw)':'min(720,ih)':force_original_aspect_ratio=decrease:force_divisible_by=2,fps=24,format=yuv420p";
        assert_eq!(build_video_filter(profile, None), expected);
        for encoder in [VideoEncoder::Libx264, VideoEncoder::H264VideoToolbox] {
            let args = source_args_with_probe(
                vec!["-i".to_owned(), "pipe:0".to_owned()],
                profile,
                encoder,
                None,
                true,
            );
            assert!(args.windows(2).any(|w| w == ["-vf", expected]));
        }
    }

    #[test]
    fn build_video_filter_does_not_upscale_smaller_probed_source() {
        let profile = Profile {
            width: 1280,
            height: 720,
            fps: 24,
            bitrate: 900,
        };
        let base_probe = VideoProbe {
            codec_name: "h264".into(),
            profile: "High".into(),
            has_b_frames: 2,
            width: 640,
            height: 360,
            fps: Some(24.0),
            bit_rate_kbps: Some(500),
            pix_fmt: Some("yuv420p".into()),
        };
        assert_eq!(
            build_video_filter(profile, Some(&base_probe)),
            "fps=24,format=yuv420p"
        );

        let portrait_probe = VideoProbe {
            width: 480,
            height: 640,
            ..base_probe.clone()
        };
        assert_eq!(
            build_video_filter(profile, Some(&portrait_probe)),
            "fps=24,format=yuv420p"
        );

        let odd_probe = VideoProbe {
            width: 641,
            height: 361,
            ..base_probe.clone()
        };
        assert_eq!(
            build_video_filter(profile, Some(&odd_probe)),
            "scale=640:360,fps=24,format=yuv420p"
        );

        let larger_probe = VideoProbe {
            width: 1920,
            height: 1080,
            ..base_probe
        };
        assert_eq!(
            build_video_filter(profile, Some(&larger_probe)),
            "scale=1280:720,fps=24,format=yuv420p"
        );
    }

    #[test]
    fn pli_gate_rate_limits_to_at_most_once_per_second() {
        let t0 = Instant::now();
        let mut gate = PliGate::default();
        assert!(gate.allow(t0, true));
        assert!(!gate.allow(t0, true));
        assert!(!gate.allow(t0 + Duration::from_millis(999), true));
        assert!(gate.allow(t0 + Duration::from_secs(1), true));
        assert!(!gate.allow(t0 + Duration::from_millis(1500), true));
        assert!(gate.allow(t0 + Duration::from_secs(2), true));
    }

    #[test]
    fn pli_gate_lets_slow_encoder_deliver_first_keyframe() {
        let t0 = Instant::now();
        let mut gate = PliGate::default();
        // The initial encoder is still preparing; even the first PLI must wait.
        assert!(!gate.allow(t0, false));
        assert!(gate.allow(t0, true));
        let mut restarts = 1;
        let mut encoder_started = t0;
        let mut first_key_sent = false;
        let mut keys_received = 0;
        // Fake encoder takes 3.5 s to produce its first keyframe after restart.
        // PLI every second used to reset this deadline indefinitely.
        for tick in 1..=7 {
            let now = t0 + Duration::from_millis(tick * 500);
            if now.duration_since(encoder_started) >= Duration::from_millis(3500) {
                first_key_sent = true;
                keys_received += 1;
            }
            if tick % 2 == 0 && gate.allow(now, first_key_sent) {
                restarts += 1;
                encoder_started = now;
                first_key_sent = false;
            }
        }
        assert_eq!(restarts, 1, "PLI must not kill an encoder still waiting for IDR");
        assert_eq!(keys_received, 1, "slow encoder must deliver its keyframe");
        assert!(gate.allow(t0 + Duration::from_secs(4), first_key_sent));
    }

    #[tokio::test]
    async fn source_restarts_encoder_on_pli_and_rate_limits() {
        let profile = Profile {
            width: 320,
            height: 180,
            fps: 15,
            bitrate: 200,
        };
        let (tx, mut rx) = tokio_mpsc::channel(32);
        let feedback = Arc::new(Mutex::new(Feedback::default()));
        let source_info = Arc::new(Mutex::new(None));
        let key_req = Arc::new(KeyRequest::new());
        let task = tokio::spawn(source(
            Source::Test,
            profile,
            1u64,
            false,
            tx,
            feedback,
            source_info.clone(),
            key_req.clone(),
        ));

        let first = tokio::time::timeout(Duration::from_secs(8), rx.recv())
            .await
            .expect("timed out waiting for first frame")
            .expect("video source closed before first frame");
        assert!(first.key, "first frame must be a keyframe");

        let got_non_key = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(frame) = rx.recv().await {
                if !frame.key {
                    return true;
                }
            }
            false
        })
        .await
        .unwrap_or(false);
        assert!(got_non_key, "expected a non-keyframe before requesting PLI");

        key_req.request();
        tokio::time::sleep(Duration::from_millis(20)).await;
        key_req.request();

        let got_new_key = tokio::time::timeout(Duration::from_millis(980), async {
            while let Some(frame) = rx.recv().await {
                if frame.key {
                    return true;
                }
            }
            false
        })
        .await
        .unwrap_or(false);
        assert!(got_new_key, "expected a new keyframe within 1s after PLI");

        let info = source_info
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .expect("source_info must be populated");
        assert_eq!(info.0, 1u64);
        assert_eq!(info.1.restarts, 1u32);
        assert_eq!(info.1.pli_restarts, 1u32);

        task.abort();
        let _ = task.await;
    }

    #[test]
    fn encoded_sps_reports_unprobed_geometry_and_preserves_padding() {
        let profile = Profile { width: 1280, height: 720, fps: 24, bitrate: 900 };
        for (width, height, expected) in [(640, 360, (640, 360)), (480, 640, (480, 640)), (1920, 1440, (1280, 720))] {
            let probe = VideoProbe { codec_name: "mjpeg".into(), profile: String::new(), has_b_frames: 0,
                width, height, fps: Some(24.0), bit_rate_kbps: None, pix_fmt: None };
            for measured in [None, Some(&probe)] {
                let mut args = source_args_for_mode(
                    vec!["-f".into(), "lavfi".into(), "-i".into(), format!("testsrc2=size={width}x{height}:rate=24:duration=0.15")],
                    profile, VideoMode::Transcode(VideoEncoder::Libx264), measured);
                args.splice(args.len()-1..args.len()-1, ["-frames:v".into(), "2".into()]);
                let output = std::process::Command::new(ffmpeg_bin()).args(args).output().expect("FFmpeg required");
                assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
                assert_eq!(encoded_size(&output.stdout), Some(expected), "source={width}x{height}, probe={}", measured.is_some());
                let info = Mutex::new(Some((7, resolved_source_info(VideoMode::Transcode(VideoEncoder::Libx264), profile, measured, 0, 0, 0))));
                update_encoded_size(&info, 7, &output.stdout);
                let actual = info.lock().unwrap().unwrap().1;
                assert_eq!((actual.width, actual.height), expected);
                info.lock().unwrap().as_mut().unwrap().1.width = 123;
                update_encoded_size(&info, 8, &output.stdout); // stale generations cannot overwrite live info
                assert_eq!(info.lock().unwrap().unwrap().1.width, 123);
            }
        }
        assert_eq!(encoded_size(&[]), None);
        assert_eq!(encoded_size(&[0, 0, 1, 0x67, 0x42]), None);
    }

    #[test]
    fn decode_and_stream_args_allow_macroblock_aligned_1080p_and_stay_pipe_only() {
        for codec in [h264::Codec::H264, h264::Codec::Hevc] {
            for args in [decode_args(0, codec), stream_args(codec)] {
                assert!(args.windows(2).any(|w| w == ["-protocol_whitelist", "pipe"]));
                let max_pixels: u64 = args
                    .windows(2)
                    .find_map(|w| (w[0] == "-max_pixels").then(|| w[1].parse::<u64>().unwrap()))
                    .expect("missing -max_pixels");
                assert!(max_pixels >= 2_088_960u64 && max_pixels <= 4_194_304u64);
                let max_alloc: u64 = args
                    .windows(2)
                    .find_map(|w| (w[0] == "-max_alloc").then(|| w[1].parse::<u64>().unwrap()))
                    .expect("missing -max_alloc");
                assert_eq!(max_alloc, 33_554_432u64);
            }
        }
    }

}
