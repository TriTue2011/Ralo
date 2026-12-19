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
pub const DEFAULT_INITIAL_VIDEO_BITRATE_KBPS: u32 = 1500;
pub const DEFAULT_VIDEO_BITRATE_KBPS: u32 = 2500;
pub const MAX_VIDEO_BITRATE_KBPS: u32 = 2500;
const GOP_SECONDS: u32 = 3;
const ADAPT_MAX_LEVEL: usize = 3;
#[allow(dead_code)]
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

#[allow(dead_code)]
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

/// Bậc chất lượng video/audio theo bảng thang bậc của Zalo APK (`BandwidthProfileManager::_init`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BandwidthProfile {
    pub id: u8,
    pub bitrate_kbps: u32,
    pub fps: u32,
    pub short_edge: u32,
    pub audio_kbps: u32,
}

pub const SW_BANDWIDTH_PROFILES: [BandwidthProfile; 19] = [
    BandwidthProfile { id: 1, bitrate_kbps: 30, fps: 8, short_edge: 240, audio_kbps: 32 },
    BandwidthProfile { id: 2, bitrate_kbps: 100, fps: 10, short_edge: 240, audio_kbps: 32 },
    BandwidthProfile { id: 3, bitrate_kbps: 200, fps: 10, short_edge: 240, audio_kbps: 32 },
    BandwidthProfile { id: 4, bitrate_kbps: 300, fps: 15, short_edge: 360, audio_kbps: 32 },
    BandwidthProfile { id: 5, bitrate_kbps: 400, fps: 15, short_edge: 360, audio_kbps: 64 },
    BandwidthProfile { id: 6, bitrate_kbps: 500, fps: 20, short_edge: 360, audio_kbps: 64 },
    BandwidthProfile { id: 7, bitrate_kbps: 600, fps: 24, short_edge: 360, audio_kbps: 64 },
    BandwidthProfile { id: 8, bitrate_kbps: 700, fps: 24, short_edge: 360, audio_kbps: 64 },
    BandwidthProfile { id: 9, bitrate_kbps: 800, fps: 24, short_edge: 540, audio_kbps: 64 },
    BandwidthProfile { id: 10, bitrate_kbps: 900, fps: 24, short_edge: 540, audio_kbps: 64 },
    BandwidthProfile { id: 11, bitrate_kbps: 1000, fps: 24, short_edge: 540, audio_kbps: 64 },
    BandwidthProfile { id: 12, bitrate_kbps: 1100, fps: 24, short_edge: 540, audio_kbps: 64 },
    BandwidthProfile { id: 13, bitrate_kbps: 1200, fps: 24, short_edge: 0, audio_kbps: 64 },
    BandwidthProfile { id: 14, bitrate_kbps: 1300, fps: 24, short_edge: 0, audio_kbps: 64 },
    BandwidthProfile { id: 15, bitrate_kbps: 1400, fps: 24, short_edge: 0, audio_kbps: 64 },
    BandwidthProfile { id: 16, bitrate_kbps: 1500, fps: 24, short_edge: 0, audio_kbps: 64 },
    BandwidthProfile { id: 17, bitrate_kbps: 1800, fps: 24, short_edge: 0, audio_kbps: 64 },
    BandwidthProfile { id: 18, bitrate_kbps: 2100, fps: 24, short_edge: 0, audio_kbps: 64 },
    BandwidthProfile { id: 19, bitrate_kbps: 2500, fps: 24, short_edge: 0, audio_kbps: 64 },
];

pub const HW_BANDWIDTH_PROFILES: [BandwidthProfile; 19] = [
    BandwidthProfile { id: 1, bitrate_kbps: 30, fps: 8, short_edge: 240, audio_kbps: 32 },
    BandwidthProfile { id: 2, bitrate_kbps: 100, fps: 10, short_edge: 240, audio_kbps: 32 },
    BandwidthProfile { id: 3, bitrate_kbps: 200, fps: 10, short_edge: 240, audio_kbps: 32 },
    BandwidthProfile { id: 4, bitrate_kbps: 300, fps: 15, short_edge: 360, audio_kbps: 32 },
    BandwidthProfile { id: 5, bitrate_kbps: 400, fps: 15, short_edge: 360, audio_kbps: 64 },
    BandwidthProfile { id: 6, bitrate_kbps: 500, fps: 20, short_edge: 360, audio_kbps: 64 },
    BandwidthProfile { id: 7, bitrate_kbps: 600, fps: 24, short_edge: 360, audio_kbps: 64 },
    BandwidthProfile { id: 8, bitrate_kbps: 700, fps: 24, short_edge: 360, audio_kbps: 64 },
    BandwidthProfile { id: 9, bitrate_kbps: 800, fps: 24, short_edge: 540, audio_kbps: 64 },
    BandwidthProfile { id: 10, bitrate_kbps: 900, fps: 30, short_edge: 540, audio_kbps: 64 },
    BandwidthProfile { id: 11, bitrate_kbps: 1000, fps: 30, short_edge: 540, audio_kbps: 64 },
    BandwidthProfile { id: 12, bitrate_kbps: 1100, fps: 30, short_edge: 540, audio_kbps: 64 },
    BandwidthProfile { id: 13, bitrate_kbps: 1200, fps: 30, short_edge: 0, audio_kbps: 64 },
    BandwidthProfile { id: 14, bitrate_kbps: 1300, fps: 30, short_edge: 0, audio_kbps: 64 },
    BandwidthProfile { id: 15, bitrate_kbps: 1400, fps: 30, short_edge: 0, audio_kbps: 64 },
    BandwidthProfile { id: 16, bitrate_kbps: 1500, fps: 30, short_edge: 0, audio_kbps: 64 },
    BandwidthProfile { id: 17, bitrate_kbps: 1800, fps: 30, short_edge: 0, audio_kbps: 64 },
    BandwidthProfile { id: 18, bitrate_kbps: 2100, fps: 30, short_edge: 0, audio_kbps: 64 },
    BandwidthProfile { id: 19, bitrate_kbps: 2500, fps: 30, short_edge: 0, audio_kbps: 64 },
];

fn resolution_tier(rung: BandwidthProfile) -> u8 {
    if rung.short_edge >= 720u32
        || (rung.short_edge == 0u32 && rung.bitrate_kbps >= MIN_HD_BITRATE_KBPS)
    {
        3u8
    } else if rung.short_edge >= 540u32
        || (rung.short_edge == 0u32 && rung.bitrate_kbps >= MIN_540P_BITRATE_KBPS)
    {
        2u8
    } else if rung.short_edge >= 360u32
        || (rung.short_edge == 0u32 && rung.bitrate_kbps > 200u32)
    {
        1u8
    } else {
        0u8
    }
}

const BWE_DEFICIT_DOWNGRADE_HOLD: Duration = Duration::from_secs(3);
const BWE_SAME_TIER_UPGRADE_HOLD: Duration = Duration::from_secs(5);
const BWE_RES_UPGRADE_MIN_HOLD: Duration = Duration::from_secs(20);
const BWE_RES_UPGRADE_MAX_HOLD: Duration = Duration::from_secs(180);
const BWE_RES_MIN_CHANGE_GAP: Duration = Duration::from_secs(15);
const BWE_UPGRADE_MIN_SAMPLES: u32 = 2u32;
const BWE_BACKOFF_RESET_CALM: Duration = Duration::from_secs(120);

/// Điều phối chọn bậc chất lượng theo BWE với hysteresis hạ/tăng bậc chống dao động.
pub struct BandwidthProfileManager {
    profiles: &'static [BandwidthProfile],
    cur_idx: usize,
    max_idx: usize,
    stable_since: Option<Instant>,
    stable_samples: u32,
    calm_since: Option<Instant>,
    deficit_since: Option<Instant>,
    last_res_change: Option<Instant>,
    tier_backoff_exp: [u32; 4],
}

impl BandwidthProfileManager {
    pub fn new(hw: bool, start_kbps: u32, max_kbps: u32) -> Self {
        let profiles: &'static [BandwidthProfile] = if hw {
            &HW_BANDWIDTH_PROFILES
        } else {
            &SW_BANDWIDTH_PROFILES
        };
        let max_idx = profiles
            .iter()
            .rposition(|p| p.bitrate_kbps <= max_kbps)
            .unwrap_or(0);
        let cur_idx = profiles[..=max_idx]
            .iter()
            .rposition(|p| p.bitrate_kbps <= start_kbps)
            .unwrap_or(0);
        Self {
            profiles,
            cur_idx,
            max_idx,
            stable_since: None,
            stable_samples: 0u32,
            calm_since: None,
            deficit_since: None,
            last_res_change: None,
            tier_backoff_exp: [0u32; 4],
        }
    }

    pub fn current(&self) -> BandwidthProfile {
        self.profiles[self.cur_idx]
    }

    pub fn max_profile(&self) -> BandwidthProfile {
        self.profiles[self.max_idx]
    }

    pub fn estimate(&mut self, target_kbps: u32, now: Instant) -> Option<BandwidthProfile> {
        let cur = self.profiles[self.cur_idx];
        if self.cur_idx > 0 && target_kbps < cur.bitrate_kbps {
            self.stable_since = None;
            self.stable_samples = 0u32;
            self.calm_since = None;
            let since = *self.deficit_since.get_or_insert(now);
            if now.saturating_duration_since(since) >= BWE_DEFICIT_DOWNGRADE_HOLD {
                let new_idx = self.profiles[..self.cur_idx]
                    .iter()
                    .rposition(|p| p.bitrate_kbps <= target_kbps)
                    .unwrap_or(0usize);
                let old_tier = resolution_tier(cur);
                let new_tier = resolution_tier(self.profiles[new_idx]);
                if new_tier < old_tier {
                    self.last_res_change = Some(now);
                    let slot = usize::from(old_tier);
                    self.tier_backoff_exp[slot] = self.tier_backoff_exp[slot]
                        .saturating_add(1u32)
                        .min(4u32);
                }
                self.cur_idx = new_idx;
                self.deficit_since = None;
                return Some(self.profiles[self.cur_idx]);
            }
            return None;
        }

        self.deficit_since = None;
        let calm_start = *self.calm_since.get_or_insert(now);
        if now.saturating_duration_since(calm_start) >= BWE_BACKOFF_RESET_CALM {
            for exp in &mut self.tier_backoff_exp {
                *exp = exp.saturating_sub(1u32);
            }
            self.calm_since = Some(now);
        }

        if self.cur_idx < self.max_idx {
            let next = self.profiles[self.cur_idx + 1];
            if target_kbps >= next.bitrate_kbps {
                let since = *self.stable_since.get_or_insert(now);
                self.stable_samples = self.stable_samples.saturating_add(1u32);
                let cur_tier = resolution_tier(cur);
                let next_tier = resolution_tier(next);
                if next_tier == cur_tier {
                    if self.stable_samples >= BWE_UPGRADE_MIN_SAMPLES
                        && now.saturating_duration_since(since) >= BWE_SAME_TIER_UPGRADE_HOLD
                    {
                        let step_cap: u32 = (cur.bitrate_kbps.saturating_mul(3u32) / 2u32)
                            .max(next.bitrate_kbps)
                            .min(target_kbps);
                        let rel: usize = self.profiles[self.cur_idx + 1..=self.max_idx]
                            .iter()
                            .take_while(|p| resolution_tier(**p) == cur_tier)
                            .enumerate()
                            .filter(|(_, p)| p.bitrate_kbps <= step_cap)
                            .map(|(i, _)| i)
                            .last()
                            .unwrap_or(0usize);
                        self.cur_idx = self.cur_idx + 1usize + rel;
                        self.stable_since = None;
                        self.stable_samples = 0u32;
                        return Some(self.profiles[self.cur_idx]);
                    }
                } else {
                    let exp: u32 = self.tier_backoff_exp[usize::from(next_tier)].min(4u32);
                    let hold_secs: u64 = BWE_RES_UPGRADE_MIN_HOLD
                        .as_secs()
                        .saturating_mul(1u64 << exp)
                        .min(BWE_RES_UPGRADE_MAX_HOLD.as_secs());
                    let req_hold = Duration::from_secs(hold_secs);
                    let gap_ok = self
                        .last_res_change
                        .is_none_or(|t| now.saturating_duration_since(t) >= BWE_RES_MIN_CHANGE_GAP);
                    if self.stable_samples >= BWE_UPGRADE_MIN_SAMPLES
                        && now.saturating_duration_since(since) >= req_hold
                        && gap_ok
                    {
                        let step_cap: u32 = (cur.bitrate_kbps.saturating_mul(3u32) / 2u32)
                            .max(next.bitrate_kbps)
                            .min(target_kbps);
                        let rel: usize = self.profiles[self.cur_idx + 1..=self.max_idx]
                            .iter()
                            .take_while(|p| resolution_tier(**p) == next_tier)
                            .enumerate()
                            .filter(|(_, p)| p.bitrate_kbps <= step_cap)
                            .map(|(i, _)| i)
                            .last()
                            .unwrap_or(0usize);
                        self.last_res_change = Some(now);
                        self.cur_idx = self.cur_idx + 1usize + rel;
                        self.stable_since = None;
                        self.stable_samples = 0u32;
                        return Some(self.profiles[self.cur_idx]);
                    }
                }
            } else {
                self.stable_since = None;
                self.stable_samples = 0u32;
            }
        } else {
            self.stable_since = None;
            self.stable_samples = 0u32;
        }
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BandwidthTarget {
    pub target_kbps: u32,
    pub suspended: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EncoderMetrics {
    pub encoder_spawns: u32,
    pub encoder_restarts: u32,
    pub last_pli_to_idr_ms: Option<u32>,
    pub pli_idr_count: u64,
    pub active_rung: u8,
    pub target_kbps: u32,
    pub target_fps: u32,
    pub encoder_kbps: u32,
    pub encoder_fps: u32,
    pub suspended: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncoderCommand {
    ForceIdr { requested_at: Instant },
    UpdateProfile(BandwidthProfile),
    SetSuspended(bool),
}

pub trait VideoEncoderBackend {
    fn apply(&mut self, cmd: EncoderCommand) -> Result<(), VideoError>;
    fn spawn_count(&self) -> u32;
}

/// Điều khiển encoder liên tục, cập nhật tham số/IDR với `encoder_restarts == 0`.
pub struct PersistentEncoderController<B: VideoEncoderBackend> {
    backend: B,
    metrics: EncoderMetrics,
    pending_idr_at: Option<Instant>,
}

impl<B: VideoEncoderBackend> PersistentEncoderController<B> {
    pub fn new(backend: B, initial_profile: BandwidthProfile) -> Self {
        let spawns = backend.spawn_count();
        Self {
            backend,
            metrics: EncoderMetrics {
                encoder_spawns: spawns,
                encoder_restarts: 0u32,
                last_pli_to_idr_ms: None,
                pli_idr_count: 0u64,
                active_rung: initial_profile.id,
                target_kbps: initial_profile.bitrate_kbps,
                target_fps: initial_profile.fps,
                encoder_kbps: initial_profile.bitrate_kbps,
                encoder_fps: initial_profile.fps,
                suspended: false,
            },
            pending_idr_at: None,
        }
    }

    pub fn handle(&mut self, cmd: EncoderCommand) -> Result<(), VideoError> {
        self.backend.apply(cmd)?;
        self.metrics.encoder_spawns = self.backend.spawn_count();
        self.metrics.encoder_restarts = 0u32;
        match cmd {
            EncoderCommand::ForceIdr { requested_at } => {
                if self.pending_idr_at.is_none() {
                    self.pending_idr_at = Some(requested_at);
                }
            }
            EncoderCommand::UpdateProfile(profile) => {
                self.metrics.active_rung = profile.id;
                self.metrics.target_kbps = profile.bitrate_kbps;
                self.metrics.target_fps = profile.fps;
                self.metrics.encoder_kbps = profile.bitrate_kbps;
                self.metrics.encoder_fps = profile.fps;
            }
            EncoderCommand::SetSuspended(suspended) => {
                self.metrics.suspended = suspended;
            }
        }
        Ok(())
    }

    pub fn on_encoded_frame(&mut self, key: bool, at: Instant) {
        if key {
            if let Some(req_at) = self.pending_idr_at.take() {
                let ms = at
                    .saturating_duration_since(req_at)
                    .as_millis()
                    .min(u128::from(u32::MAX)) as u32;
                self.metrics.last_pli_to_idr_ms = Some(ms);
                self.metrics.pli_idr_count = self.metrics.pli_idr_count.saturating_add(1u64);
            }
        }
    }

    pub fn metrics(&self) -> EncoderMetrics {
        self.metrics
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }

    pub fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ActiveEncoderTarget {
    rung: BandwidthProfile,
    suspended: bool,
}

fn bandwidth_profile_for_adapt(profile: Profile, level: usize) -> BandwidthProfile {
    let scaled = profile.scaled(level);
    let short_edge = if level == 0 {
        0u32
    } else {
        scaled.width.min(scaled.height)
    };
    let id = match level {
        0 => 9u8,
        1 => 7u8,
        2 => 5u8,
        _ => 4u8,
    };
    BandwidthProfile {
        id,
        bitrate_kbps: scaled.bitrate,
        fps: scaled.fps,
        short_edge,
        audio_kbps: if scaled.bitrate >= 400u32 { 64u32 } else { 32u32 },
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

const MIN_PROBED_TRANSCODE_LONG_EDGE: u32 = 80;
const MIN_PROBED_TRANSCODE_SHORT_EDGE: u32 = 48;

fn probe_has_usable_size(probe: &VideoProbe) -> bool {
    let long: u32 = probe.width.max(probe.height);
    let short: u32 = probe.width.min(probe.height);
    long >= MIN_PROBED_TRANSCODE_LONG_EDGE && short >= MIN_PROBED_TRANSCODE_SHORT_EDGE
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
    if !probe_has_usable_size(probe) || probe.width % 2 != 0 || probe.height % 2 != 0 {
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

pub(crate) fn fixed_canvas_profile(profile: Profile, max_short_edge: Option<u32>) -> Profile {
    let base_w: u32 = (profile.width & !1u32).max(2u32);
    let base_h: u32 = (profile.height & !1u32).max(2u32);
    let Some(limit) = max_short_edge.filter(|&e| e >= 2u32) else {
        return Profile { width: base_w, height: base_h, ..profile };
    };
    let short: u32 = base_w.min(base_h);
    if short <= limit {
        return Profile { width: base_w, height: base_h, ..profile };
    }
    let scale: f64 = f64::from(limit) / f64::from(short);
    let even = |n: u32| -> u32 {
        ((f64::from(n) * scale / 2.0).round_ties_even().max(1.0) as u32) * 2u32
    };
    Profile {
        width: even(base_w).min(base_w).max(2u32),
        height: even(base_h).min(base_h).max(2u32),
        ..profile
    }
}

pub(crate) const MIN_540P_BITRATE_KBPS: u32 = 800u32;
pub(crate) const MIN_HD_BITRATE_KBPS: u32 = 1200u32;

pub(crate) fn encoder_size_for_rung(
    capture_w: u32,
    capture_h: u32,
    rung: BandwidthProfile,
    enc_kbps: u32,
) -> (u32, u32) {
    let base = Profile {
        width: capture_w,
        height: capture_h,
        fps: rung.fps.max(1u32),
        bitrate: enc_kbps,
    };
    let cap: Option<u32> = if enc_kbps < MIN_HD_BITRATE_KBPS {
        let bitrate_cap: u32 = if enc_kbps <= 200u32 {
            240u32
        } else if enc_kbps < MIN_540P_BITRATE_KBPS {
            360u32
        } else {
            540u32
        };
        let edge: u32 = if rung.short_edge >= 2u32 {
            rung.short_edge.min(bitrate_cap)
        } else {
            bitrate_cap
        };
        Some(edge)
    } else if rung.short_edge >= 2u32 {
        Some(rung.short_edge)
    } else {
        None
    };
    let fitted = fixed_canvas_profile(base, cap);
    (fitted.width, fitted.height)
}

fn effective_transcode_size(profile: Profile, probe: Option<&VideoProbe>) -> (u32, u32) {
    let prof_w: u32 = (profile.width & !1u32).max(2u32);
    let prof_h: u32 = (profile.height & !1u32).max(2u32);
    if let Some(p) = probe {
        if probe_has_usable_size(p) && p.width <= prof_w && p.height <= prof_h {
            return ((p.width & !1u32).max(2u32), (p.height & !1u32).max(2u32));
        }
    }
    (prof_w, prof_h)
}

fn rung_tier_label(rung: BandwidthProfile) -> &'static str {
    if rung.short_edge >= 720u32 {
        "720p"
    } else if rung.short_edge >= 540u32 {
        "540p"
    } else if rung.short_edge >= 360u32 {
        "360p"
    } else if rung.short_edge > 0u32 {
        "240p"
    } else if rung.bitrate_kbps >= MIN_HD_BITRATE_KBPS {
        "720p"
    } else if rung.bitrate_kbps >= MIN_540P_BITRATE_KBPS {
        "540p"
    } else if rung.bitrate_kbps > 200u32 {
        "360p"
    } else {
        "240p"
    }
}

fn apply_initial_bwe_rung_info(info: &mut super::media::VideoSourceInfo, rung: BandwidthProfile) {
    info.fps = rung.fps;
    info.kbps = Some(rung.bitrate_kbps);
    info.level = rung.id;
    info.target_level = Some(rung.id);
    info.target_kbps = Some(rung.bitrate_kbps);
    info.target_fps = Some(rung.fps);
    info.target_tier = Some(rung_tier_label(rung));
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
            reason: Some("init"),
            target_level: None,
            target_kbps: None,
            target_fps: None,
            target_tier: None,
        },
        _ => {
            // Leave width/height at (0, 0) until `update_encoded_size` parses actual H.264 SPS
            // from the encoder output so `stage=video_source` reports real output geometry.
            super::media::VideoSourceInfo {
                passthrough: false,
                width: 0u32,
                height: 0u32,
                fps: profile.fps,
                kbps: Some(profile.bitrate),
                level,
                restarts,
                pli_restarts,
                reason: Some("init"),
                target_level: None,
                target_kbps: None,
                target_fps: None,
                target_tier: None,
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
    if probe.is_none_or(|p| !probe_has_usable_size(p)) {
        let width: u32 = (profile.width & !1u32).max(2u32);
        let height: u32 = (profile.height & !1u32).max(2u32);
        let fps: u32 = profile.fps;
        // Live unprobed (or tiny-placeholder) sources lock to a fixed output canvas
        // (scale + pad, preserving aspect ratio) so persistent yuv4mpegpipe never gets
        // stuck at a placeholder size or breaks on mid-stream resolution changes.
        return format!(
            "scale={width}:{height}:force_original_aspect_ratio=decrease:force_divisible_by=2,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps={fps},format=yuv420p"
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

const PLI_IDR_COOLDOWN: Duration = Duration::from_millis(300);

fn persistent_encoder_gop(profile: Profile) -> u32 {
    (profile.fps.saturating_mul(2u32)).clamp(24u32, 60u32)
}

fn pli_flush_frame_counts(frames_written: u64, gop: u32) -> (u64, u64) {
    let g = u64::from(gop.max(1u32));
    if g == 1u64 {
        return (0u64, 2u64);
    }
    let pos = frames_written % g;
    if pos == 0u64 {
        (0u64, 2u64)
    } else if pos == 1u64 {
        (0u64, 1u64)
    } else {
        let filler = g - pos;
        (filler, filler + 2u64)
    }
}

fn persistent_encoder_args(profile: Profile, encoder: VideoEncoder) -> Vec<String> {
    persistent_encoder_args_for_input(profile, None, encoder)
}

fn persistent_encoder_args_for_input(
    profile: Profile,
    input_size: Option<(u32, u32)>,
    encoder: VideoEncoder,
) -> Vec<String> {
    let gop = persistent_encoder_gop(profile);
    let kbps = profile.bitrate.max(30u32);
    let mut args: Vec<String> = [
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostdin",
        "-threads",
        "2",
        "-max_alloc",
        "16777216",
        "-probesize",
        "32",
        "-analyzeduration",
        "0",
        "-f",
        "yuv4mpegpipe",
        "-i",
        "pipe:0",
        "-an",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    if let Some((in_w, in_h)) = input_size {
        let out_w: u32 = (profile.width & !1u32).max(2u32);
        let out_h: u32 = (profile.height & !1u32).max(2u32);
        if out_w < in_w || out_h < in_h {
            args.push("-sws_flags".to_owned());
            args.push("fast_bilinear".to_owned());
            args.push("-vf".to_owned());
            args.push(format!("scale={out_w}:{out_h}"));
        }
    }
    match encoder {
        VideoEncoder::Libx264 => {
            let buf_kbps = (kbps / 2u32).max(60u32);
            args.extend(
                [
                    "-c:v",
                    "libx264",
                    "-profile:v",
                    "baseline",
                    "-level",
                    "3.1",
                    "-preset",
                    "superfast",
                    "-tune",
                    "zerolatency",
                    "-b:v",
                ]
                .into_iter()
                .map(str::to_owned),
            );
            args.push(format!("{kbps}k"));
            args.push("-maxrate".to_owned());
            args.push(format!("{kbps}k"));
            args.push("-bufsize".to_owned());
            args.push(format!("{buf_kbps}k"));
            args.extend([
                "-g".to_owned(),
                gop.to_string(),
                "-keyint_min".to_owned(),
                "1".to_owned(),
                "-sc_threshold".to_owned(),
                "0".to_owned(),
                "-bf".to_owned(),
                "0".to_owned(),
                "-x264-params".to_owned(),
                format!("aud=1:repeat-headers=1:vbv-maxrate={kbps}:vbv-bufsize={buf_kbps}"),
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
            args.push(format!("{kbps}k"));
            args.push("-maxrate".to_owned());
            args.push(format!("{kbps}k"));
            args.push("-bufsize".to_owned());
            args.push(format!("{}k", kbps.saturating_mul(2u32)));
            args.extend([
                "-g".to_owned(),
                gop.to_string(),
                "-keyint_min".to_owned(),
                "1".to_owned(),
                "-sc_threshold".to_owned(),
                "0".to_owned(),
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

fn box_smooth_plane(src: &[u8], dst: &mut [u8], pw: usize, ph: usize, factor: usize) {
    let f = factor.max(1);
    for by in (0..ph).step_by(f) {
        let y_end = (by + f).min(ph);
        for bx in (0..pw).step_by(f) {
            let x_end = (bx + f).min(pw);
            let mut sum = 0u32;
            let mut count = 0u32;
            for y in by..y_end {
                let row = y * pw;
                for x in bx..x_end {
                    sum += u32::from(src[row + x]);
                    count += 1u32;
                }
            }
            let avg = ((sum + count / 2u32) / count.max(1u32)) as u8;
            for y in by..y_end {
                let row = y * pw;
                dst[row + bx..row + x_end].fill(avg);
            }
        }
    }
}

/// Giảm chi tiết ảnh YUV420p theo khối hộp mà vẫn giữ nguyên kích thước `w x h` cho encoder liên tục.
pub fn downscale_detail_yuv420p(
    src: &[u8],
    w: usize,
    h: usize,
    target_short_edge: usize,
) -> std::borrow::Cow<'_, [u8]> {
    if w == 0 || h == 0 || w % 2 != 0 || h % 2 != 0 || target_short_edge == 0 {
        return std::borrow::Cow::Borrowed(src);
    }
    let short = w.min(h);
    if target_short_edge >= short {
        return std::borrow::Cow::Borrowed(src);
    }
    let y_len = match w.checked_mul(h) {
        Some(n) => n,
        None => return std::borrow::Cow::Borrowed(src),
    };
    let uv_w = w / 2;
    let uv_h = h / 2;
    let uv_len = uv_w * uv_h;
    let total_len = match y_len.checked_add(uv_len.saturating_mul(2)) {
        Some(n) => n,
        None => return std::borrow::Cow::Borrowed(src),
    };
    if src.len() < total_len {
        return std::borrow::Cow::Borrowed(src);
    }
    let f = ((short + target_short_edge / 2) / target_short_edge).max(2);
    let mut dst = vec![0u8; total_len];
    let (src_y, src_uv) = src[..total_len].split_at(y_len);
    let (src_u, src_v) = src_uv.split_at(uv_len);
    let (dst_y, dst_uv) = dst.split_at_mut(y_len);
    let (dst_u, dst_v) = dst_uv.split_at_mut(uv_len);
    box_smooth_plane(src_y, dst_y, w, h, f);
    box_smooth_plane(src_u, dst_u, uv_w, uv_h, f);
    box_smooth_plane(src_v, dst_v, uv_w, uv_h, f);
    std::borrow::Cow::Owned(dst)
}

fn frame_interval(fps: u32) -> Duration {
    let clamped = fps.clamp(1u32, 60u32);
    Duration::from_nanos(1_000_000_000u64 / u64::from(clamped))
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

fn update_source_info_and_metrics(
    source_info: &Mutex<Option<(u64, super::media::VideoSourceInfo)>>,
    encoder_metrics: &Mutex<EncoderMetrics>,
    generation: u64,
    target: ActiveEncoderTarget,
    level: u8,
    reason: &'static str,
) {
    {
        let mut guard = source_info.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((g, info)) = guard.as_mut() {
            if *g == generation && !info.passthrough {
                info.target_level = Some(level);
                info.target_kbps = Some(target.rung.bitrate_kbps);
                info.target_fps = Some(target.rung.fps);
                info.target_tier = Some(rung_tier_label(target.rung));
                info.reason = Some(reason);
            }
        }
    }
    let mut m = encoder_metrics.lock().unwrap_or_else(|e| e.into_inner());
    m.active_rung = target.rung.id;
    m.target_kbps = target.rung.bitrate_kbps;
    m.target_fps = target.rung.fps;
    m.suspended = target.suspended;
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
    source_with_bwe(
        source,
        profile,
        generation,
        allow_loopback,
        tx,
        feedback,
        source_info,
        key_req,
        None,
        Arc::new(Mutex::new(EncoderMetrics::default())),
    )
    .await
}

fn apply_bwe_target(
    mgr: Option<&mut BandwidthProfileManager>,
    current: &mut ActiveEncoderTarget,
    bwe: BandwidthTarget,
    has_bwe_feedback: bool,
    now: Instant,
) -> Option<&'static str> {
    let mut reason: Option<&'static str> = None;
    if has_bwe_feedback && !bwe.suspended {
        if let Some(mgr) = mgr {
            if let Some(new_rung) = mgr.estimate(bwe.target_kbps, now) {
                let prev_id = current.rung.id;
                current.rung = new_rung;
                reason = Some(if new_rung.id < prev_id { "bwe_down" } else { "bwe_up" });
            }
        }
    }
    if current.suspended != bwe.suspended {
        current.suspended = bwe.suspended;
        reason = Some(if bwe.suspended { "bwe_suspend" } else { "bwe_resume" });
    }
    reason
}

fn adapt_target_update(
    profile: Profile,
    prev_level: usize,
    new_level: usize,
    current_target: &mut ActiveEncoderTarget,
) -> (u8, &'static str) {
    current_target.rung = bandwidth_profile_for_adapt(profile, new_level);
    let reason = if new_level > prev_level { "adapt_down" } else { "adapt_up" };
    (current_target.rung.id, reason)
}

pub async fn source_with_bwe(
    source: Source,
    profile: Profile,
    generation: u64,
    allow_loopback: bool,
    tx: tokio_mpsc::Sender<VideoFrame>,
    feedback: Arc<Mutex<Feedback>>,
    source_info: Arc<Mutex<Option<(u64, super::media::VideoSourceInfo)>>>,
    key_req: Arc<KeyRequest>,
    mut bwe_rx: Option<watch::Receiver<BandwidthTarget>>,
    encoder_metrics: Arc<Mutex<EncoderMetrics>>,
) -> Result<(), VideoError> {
    let adapt_enabled = !std::env::var("ZALO_PC_VIDEO_ADAPT").is_ok_and(|v| {
        matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no")
    });
    let binary = ffmpeg_bin();
    let encoder = tokio::task::spawn_blocking(move || detect_video_encoder_cached(&binary, cfg!(target_os = "macos")))
        .await
        .map_err(|_| VideoError::Failed)??;
    let hw = matches!(encoder, VideoEncoder::H264VideoToolbox);
    let initial_bwe = bwe_rx.as_mut().map(|rx| *rx.borrow_and_update());
    let mut has_bwe_feedback =
        initial_bwe.is_some_and(|bwe| bwe.target_kbps > 0u32 || bwe.suspended);
    let mut bwe_mgr = initial_bwe.map(|bwe| {
        let max_kbps = profile.bitrate;
        let start_kbps = if bwe.target_kbps > 0u32 {
            bwe.target_kbps.min(max_kbps)
        } else {
            profile.bitrate.min(DEFAULT_INITIAL_VIDEO_BITRATE_KBPS)
        };
        BandwidthProfileManager::new(hw, start_kbps, max_kbps)
    });
    let initial_target = match (&bwe_mgr, initial_bwe) {
        (Some(mgr), Some(bwe)) => ActiveEncoderTarget {
            rung: mgr.current(),
            suspended: bwe.suspended,
        },
        _ => ActiveEncoderTarget {
            rung: bandwidth_profile_for_adapt(profile, 0),
            suspended: false,
        },
    };
    {
        let mut m = encoder_metrics.lock().unwrap_or_else(|e| e.into_inner());
        m.encoder_spawns = 0u32;
        m.encoder_restarts = 0u32;
        m.last_pli_to_idr_ms = None;
        m.pli_idr_count = 0u64;
        m.active_rung = initial_target.rung.id;
        m.target_kbps = initial_target.rung.bitrate_kbps;
        m.target_fps = initial_target.rung.fps;
        m.encoder_kbps = 0u32;
        m.encoder_fps = 0u32;
        m.suspended = initial_target.suspended;
    }

    let (target_tx, target_rx) = watch::channel(initial_target);
    let start = tokio::time::Instant::now();
    let mut timer = tokio::time::interval_at(start + Duration::from_secs(2), Duration::from_secs(2));
    let mut adapt = Adapt::default();
    let mut previous = *feedback.lock().unwrap_or_else(|e| e.into_inner());
    let mut current_target = initial_target;

    let first_key_sent = AtomicBool::new(false);
    let max_canvas_short_edge: Option<u32> = bwe_mgr
        .as_ref()
        .map(|mgr| mgr.max_profile().short_edge)
        .filter(|&edge| edge > 0u32);
    let initial_level = usize::from(initial_target.rung.id);
    let encode_fut = encode(
        source,
        profile,
        encoder,
        generation,
        allow_loopback,
        &tx,
        &source_info,
        initial_level,
        bwe_mgr.is_some(),
        max_canvas_short_edge,
        &first_key_sent,
        &key_req,
        target_rx,
        &encoder_metrics,
    );
    tokio::pin!(encode_fut);
    loop {
        tokio::select! {
            result = &mut encode_fut => return result,
            bwe_update = async {
                match bwe_rx.as_mut() {
                    Some(rx) => rx.changed().await.ok().map(|()| *rx.borrow_and_update()),
                    None => None,
                }
            }, if bwe_rx.is_some() => {
                match bwe_update {
                    Some(bwe) => {
                        has_bwe_feedback = true;
                        let now = Instant::now();
                        if let Some(reason) = apply_bwe_target(
                            bwe_mgr.as_mut(),
                            &mut current_target,
                            bwe,
                            has_bwe_feedback,
                            now,
                        ) {
                            let _ = target_tx.send(current_target);
                            update_source_info_and_metrics(
                                &source_info,
                                &encoder_metrics,
                                generation,
                                current_target,
                                current_target.rung.id,
                                reason,
                            );
                        }
                    }
                    None => {
                        bwe_rx = None;
                    }
                }
            }
            _ = timer.tick() => {
                let current = *feedback.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(rx) = bwe_rx.as_ref() {
                    let bwe = *rx.borrow();
                    let now = Instant::now();
                    if let Some(reason) = apply_bwe_target(
                        bwe_mgr.as_mut(),
                        &mut current_target,
                        bwe,
                        has_bwe_feedback,
                        now,
                    ) {
                        let _ = target_tx.send(current_target);
                        update_source_info_and_metrics(
                            &source_info,
                            &encoder_metrics,
                            generation,
                            current_target,
                            current_target.rung.id,
                            reason,
                        );
                    }
                }
                if adapt_enabled && bwe_rx.is_none() {
                    let prev_level = adapt.level;
                    let update = adapt.sample(previous, current, start.elapsed().as_secs());
                    previous = current;
                    if let Some(new_level) = update {
                        let keep_passthrough = passthrough_limits_from_env().is_relaxed()
                            && source_info
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .is_some_and(|(g, info)| g == generation && info.passthrough);
                        if !keep_passthrough {
                            let (target_level, reason) = adapt_target_update(
                                profile,
                                prev_level,
                                new_level,
                                &mut current_target,
                            );
                            let _ = target_tx.send(current_target);
                            update_source_info_and_metrics(
                                &source_info,
                                &encoder_metrics,
                                generation,
                                current_target,
                                target_level,
                                reason,
                            );
                        }
                    }
                } else {
                    previous = current;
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

const CAPTURE_FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(10);
// Probe HTTP đọc tới khi có khung đầu hoặc hết CAPTURE_FIRST_FRAME_TIMEOUT; mọi byte đã đọc được giữ lại để phát lại
// cho bộ mã hoá (một GET). Giới hạn thật là THỜI GIAN; trần byte chỉ để chặn bộ nhớ (16 MiB ≈ 10 s ở 12 Mbps), không được
// nhỏ tới mức luồng MPEG-TS có GOP dài chưa kịp có khung giải mã được (Codex vòng 4: 1 MiB ⇒ Ok(None) ⇒ phóng lên canvas).
const HTTP_PROBE_BUFFER_MAX: usize = 16usize * 1024usize * 1024usize;

fn parse_y4m_dimensions(header: &[u8]) -> Option<(u32, u32)> {
    let text = std::str::from_utf8(header).ok()?;
    if !text.starts_with("YUV4MPEG2 ") {
        return None;
    }
    let dim = |prefix: char| {
        text.split_whitespace()
            .find_map(|token| token.strip_prefix(prefix)?.parse::<u32>().ok())
    };
    let w = dim('W')?;
    let h = dim('H')?;
    (w > 0u32 && h > 0u32).then_some((w, h))
}

fn http_first_frame_args(input: Vec<String>) -> Vec<String> {
    let mut args: Vec<String> = [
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
    .collect();
    args.extend(input);
    args.extend(
        [
            "-an",
            "-frames:v",
            "1",
            "-threads:v",
            "1",
            "-pix_fmt",
            "yuv420p",
            "-f",
            "yuv4mpegpipe",
            "-flush_packets",
            "1",
            "pipe:1",
        ]
        .into_iter()
        .map(str::to_owned),
    );
    args
}

async fn probe_http_first_frame_with_timeout(
    input: &mut source::Input,
    timeout: Duration,
) -> Result<Option<VideoProbe>, VideoError> {
    if input.test || input.args.is_empty() {
        return Ok(None);
    }
    let args = http_first_frame_args(input.args.clone());
    let mut child = input.spawn_io(args).map_err(ffmpeg_spawn_error)?;
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill().await;
        let _ = child.wait().await;
        return Err(VideoError::Failed);
    };
    let mut reader = BufReader::new(stdout.take(PROBE_MAX_BYTES));
    let probed = tokio::time::timeout(timeout, async {
        let read_and_wait = async {
            let mut header = Vec::new();
            let read_res = reader.read_until(b'\n', &mut header).await;
            drop(reader);
            if matches!(read_res, Ok(n) if n > 0) {
                if let Some((w, h)) = parse_y4m_dimensions(&header) {
                    return Some(VideoProbe {
                        codec_name: String::new(),
                        profile: String::new(),
                        has_b_frames: 0,
                        width: w,
                        height: h,
                        fps: None,
                        bit_rate_kbps: None,
                        pix_fmt: None,
                    });
                }
            }
            let _ = child.wait().await;
            None
        };
        let feed = async {
            input.feed_http_probe_prefix(&mut stdin, HTTP_PROBE_BUFFER_MAX).await;
            drop(stdin);
            std::future::pending::<()>().await;
        };
        tokio::select! {
            res = read_and_wait => res,
            _ = feed => None,
        }
    })
    .await;
    let _ = child.kill().await;
    let _ = child.wait().await;
    match probed {
        Ok(probe) => Ok(probe),
        Err(_) => Err(VideoError::Failed),
    }
}

async fn probe_http_first_frame(input: &mut source::Input) -> Result<Option<VideoProbe>, VideoError> {
    probe_http_first_frame_with_timeout(input, CAPTURE_FIRST_FRAME_TIMEOUT).await
}

fn effective_box_smooth_short_edge(rung: BandwidthProfile) -> usize {
    if rung.bitrate_kbps <= 200u32 && rung.short_edge > 0u32 {
        rung.short_edge as usize
    } else {
        0usize
    }
}

fn bitrate_severely_mismatched(target_kbps: u32, enc_kbps: u32, max_kbps: u32) -> bool {
    let target = target_kbps.max(30u32);
    target.saturating_mul(2u32) < enc_kbps
        || (enc_kbps < max_kbps && target >= enc_kbps.saturating_mul(2u32))
}

const ENCODER_URGENT_RESTART_HOLD: Duration = Duration::from_secs(1);

fn encoder_fps_for_rung(rung: BandwidthProfile) -> u32 {
    rung.fps.clamp(1u32, 60u32)
}

fn feed_pacing_fps(enc_profile: Profile) -> u32 {
    enc_profile.fps.clamp(1u32, 60u32)
}

fn y4m_header_with_fps(header: &[u8], fps: u32) -> Vec<u8> {
    let clamped: u32 = fps.clamp(1u32, 60u32);
    let Ok(text) = std::str::from_utf8(header) else {
        return header.to_vec();
    };
    let trimmed = text.trim_end_matches(['\r', '\n']);
    let mut tokens: Vec<String> = trimmed.split_whitespace().map(str::to_owned).collect();
    let fps_tag = format!("F{clamped}:1");
    let mut replaced = false;
    for token in tokens.iter_mut().skip(1usize) {
        if token.starts_with('F') {
            *token = fps_tag.clone();
            replaced = true;
            break;
        }
    }
    if !replaced {
        tokens.push(fps_tag);
    }
    let mut out = tokens.join(" ");
    out.push('\n');
    out.into_bytes()
}

fn target_encoder_profile(
    capture_dims: (u32, u32),
    rung: BandwidthProfile,
    max_kbps: u32,
) -> Profile {
    let ceiling: u32 = max_kbps.max(30u32);
    let kbps: u32 = rung.bitrate_kbps.clamp(30u32, ceiling);
    let fps: u32 = encoder_fps_for_rung(rung);
    let (width, height) = encoder_size_for_rung(capture_dims.0, capture_dims.1, rung, kbps);
    Profile { width, height, fps, bitrate: kbps }
}

fn initial_encoder_profile(
    capture_dims: (u32, u32),
    initial_rung: BandwidthProfile,
    max_kbps: u32,
) -> Profile {
    target_encoder_profile(capture_dims, initial_rung, max_kbps)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EncoderMismatch {
    Urgent(Profile),
}

fn classify_encoder_mismatch(
    target_rung: BandwidthProfile,
    enc_profile: Profile,
    capture_dims: (u32, u32),
    max_kbps: u32,
) -> Option<EncoderMismatch> {
    let ceiling: u32 = max_kbps.max(30u32);
    let enc_kbps: u32 = enc_profile.bitrate.max(30u32);
    let next = target_encoder_profile(capture_dims, target_rung, ceiling);
    let size_changed = next.width != enc_profile.width || next.height != enc_profile.height;
    if bitrate_severely_mismatched(next.bitrate, enc_kbps, ceiling) || size_changed {
        Some(EncoderMismatch::Urgent(next))
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct EncoderRestartTracker {
    urgent_since: Option<Instant>,
}

impl EncoderRestartTracker {
    fn reset(&mut self) {
        self.urgent_since = None;
    }

    fn is_pending(&self) -> bool {
        self.urgent_since.is_some()
    }

    fn poll(
        &mut self,
        target: ActiveEncoderTarget,
        enc_profile: Profile,
        capture_dims: (u32, u32),
        max_kbps: u32,
        now: Instant,
    ) -> Option<Profile> {
        if target.suspended {
            self.reset();
            return None;
        }
        match classify_encoder_mismatch(target.rung, enc_profile, capture_dims, max_kbps) {
            None => {
                self.reset();
                None
            }
            Some(EncoderMismatch::Urgent(next)) => {
                let since = *self.urgent_since.get_or_insert(now);
                if now.saturating_duration_since(since) >= ENCODER_URGENT_RESTART_HOLD {
                    self.reset();
                    Some(next)
                } else {
                    None
                }
            }
        }
    }
}

async fn write_y4m_payload_repeat(
    enc_stdin: &mut tokio::process::ChildStdin,
    frame: &[u8],
    width: usize,
    height: usize,
    short_edge: usize,
    count: u64,
) -> Result<(), VideoError> {
    let payload = downscale_detail_yuv420p(frame, width, height, short_edge);
    let bytes = payload.as_ref();
    for _ in 0u64..count {
        enc_stdin.write_all(b"FRAME\n").await.map_err(|_| VideoError::Failed)?;
        enc_stdin.write_all(bytes).await.map_err(|_| VideoError::Failed)?;
    }
    Ok(())
}

async fn write_y4m_frame(
    enc_stdin: &mut tokio::process::ChildStdin,
    frame: &[u8],
    width: usize,
    height: usize,
    short_edge: usize,
) -> Result<(), VideoError> {
    write_y4m_payload_repeat(enc_stdin, frame, width, height, short_edge, 1u64).await
}

#[allow(clippy::too_many_arguments)]
async fn write_pli_idr_burst(
    enc_stdin: &mut tokio::process::ChildStdin,
    frame: &[u8],
    dims: (usize, usize),
    target: ActiveEncoderTarget,
    enc_profile: Profile,
    gop: u32,
    frames_written: &mut u64,
    sent_first: &mut bool,
    last_pli_burst: &mut Option<Instant>,
    pli_fast_forward: &AtomicBool,
    pace: &mut tokio::time::Interval,
    now: Instant,
) -> Result<(), VideoError> {
    let (filler, total) = pli_flush_frame_counts(*frames_written, gop);
    if filler > 0u64 {
        pli_fast_forward.store(true, Ordering::Release);
    }
    write_y4m_payload_repeat(
        enc_stdin,
        frame,
        dims.0,
        dims.1,
        effective_box_smooth_short_edge(target.rung),
        total,
    )
    .await?;
    *frames_written = frames_written.saturating_add(total);
    *sent_first = true;
    *last_pli_burst = Some(now);
    let dur = frame_interval(feed_pacing_fps(enc_profile));
    *pace = tokio::time::interval_at(tokio::time::Instant::now() + dur, dur);
    pace.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    Ok(())
}

struct PreparedEncoder {
    child: tokio::process::Child,
    stdin: tokio::process::ChildStdin,
    stdout: tokio::process::ChildStdout,
    read_buffer: Vec<u8>,
    initial_frames: Vec<VideoFrame>,
    frames_written: u64,
    profile: Profile,
    level: u8,
}

struct WarmupSlot(Option<tokio::task::JoinHandle<Result<PreparedEncoder, VideoError>>>);

impl WarmupSlot {
    fn cancel(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }
}

impl Drop for WarmupSlot {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[allow(clippy::too_many_arguments)]
async fn warmup_encoder(
    next_profile: Profile,
    next_level: u8,
    capture_dims: (u32, u32),
    header: Vec<u8>,
    mut raw_rx: watch::Receiver<Option<Arc<Vec<u8>>>>,
    generation: u64,
    encoder: VideoEncoder,
    target_rung: BandwidthProfile,
) -> Result<PreparedEncoder, VideoError> {
    let enc_args = persistent_encoder_args_for_input(next_profile, Some(capture_dims), encoder);
    let mut child = tokio::process::Command::new(ffmpeg_bin())
        .args(enc_args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(ffmpeg_spawn_error)?;
    let mut stdin = match child.stdin.take() {
        Some(s) => s,
        None => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(VideoError::Failed);
        }
    };
    let mut stdout = match child.stdout.take() {
        Some(s) => s,
        None => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(VideoError::Failed);
        }
    };
    let enc_header = y4m_header_with_fps(&header, next_profile.fps);
    if !matches!(
        tokio::time::timeout(Duration::from_secs(5), stdin.write_all(&enc_header)).await,
        Ok(Ok(()))
    ) {
        let _ = child.kill().await;
        let _ = child.wait().await;
        return Err(VideoError::Failed);
    }

    let width = capture_dims.0 as usize;
    let height = capture_dims.1 as usize;
    let short_edge = effective_box_smooth_short_edge(target_rung);
    let mut latest_frame: Option<Arc<Vec<u8>>> = raw_rx.borrow_and_update().clone();
    let mut raw_open = true;
    let mut frames_written = 0u64;
    let mut buffer = Vec::with_capacity(65536);
    let mut chunk = [0u8; 65536];
    let dur = frame_interval(feed_pacing_fps(next_profile));
    let mut pace = tokio::time::interval_at(tokio::time::Instant::now() + dur, dur);
    pace.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let deadline = tokio::time::sleep(Duration::from_secs(5));
    tokio::pin!(deadline);

    if let Some(ref frame) = latest_frame {
        if !matches!(
            tokio::time::timeout(
                Duration::from_secs(5),
                write_y4m_frame(&mut stdin, frame, width, height, short_edge),
            )
            .await,
            Ok(Ok(()))
        ) {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(VideoError::Failed);
        }
        frames_written = frames_written.saturating_add(1u64);
    }

    let res: Result<Vec<VideoFrame>, VideoError> = loop {
        tokio::select! {
            _ = &mut deadline => {
                break Err(VideoError::Failed);
            }
            raw_changed = raw_rx.changed(), if raw_open => {
                if raw_changed.is_err() {
                    raw_open = false;
                } else {
                    latest_frame = raw_rx.borrow_and_update().clone();
                    if frames_written == 0u64 {
                        if let Some(ref frame) = latest_frame {
                            if !matches!(
                                tokio::time::timeout(
                                    Duration::from_secs(5),
                                    write_y4m_frame(&mut stdin, frame, width, height, short_edge),
                                )
                                .await,
                                Ok(Ok(()))
                            ) {
                                break Err(VideoError::Failed);
                            }
                            frames_written = frames_written.saturating_add(1u64);
                            pace = tokio::time::interval_at(tokio::time::Instant::now() + dur, dur);
                            pace.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                        }
                    }
                }
            }
            _ = pace.tick(), if latest_frame.is_some() => {
                if let Some(ref frame) = latest_frame {
                    if !matches!(
                        tokio::time::timeout(
                            Duration::from_secs(5),
                            write_y4m_frame(&mut stdin, frame, width, height, short_edge),
                        )
                        .await,
                        Ok(Ok(()))
                    ) {
                        break Err(VideoError::Failed);
                    }
                    frames_written = frames_written.saturating_add(1u64);
                }
            }
            read_res = stdout.read(&mut chunk) => {
                let n = match read_res {
                    Ok(n) => n,
                    Err(_) => break Err(VideoError::Failed),
                };
                buffer.extend_from_slice(&chunk[..n]);
                let frames = access_units(&mut buffer, n == 0, generation);
                if let Some(key_pos) = frames.iter().position(|f| f.key) {
                    let initial_frames: Vec<VideoFrame> = frames.into_iter().skip(key_pos).collect();
                    break Ok(initial_frames);
                }
                if n == 0 {
                    break Err(VideoError::Failed);
                }
            }
        }
    };

    match res {
        Ok(initial_frames) => Ok(PreparedEncoder {
            child,
            stdin,
            stdout,
            read_buffer: buffer,
            initial_frames,
            frames_written,
            profile: next_profile,
            level: next_level,
        }),
        Err(err) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            Err(err)
        }
    }
}

// Keep capture/RTSP, decoding, and persistent encoder alive across PLI and bitrate changes.
// A watch slot bounds buffering to the latest decoded frame.
#[allow(clippy::too_many_arguments)]
async fn run_transcoder(
    source: Option<Source>,
    prepared_input: Option<source::Input>,
    profile: Profile,
    generation: u64,
    allow_loopback: bool,
    encoder: VideoEncoder,
    probe: Option<&VideoProbe>,
    max_canvas_short_edge: Option<u32>,
    tx: &tokio_mpsc::Sender<VideoFrame>,
    first_key_sent: &AtomicBool,
    key_req: &KeyRequest,
    source_info: &Arc<Mutex<Option<(u64, super::media::VideoSourceInfo)>>>,
    target_rx: watch::Receiver<ActiveEncoderTarget>,
    encoder_metrics: &Arc<Mutex<EncoderMetrics>>,
) -> (Result<(), VideoError>, u64) {
    let result = async {
        let capture_profile = if probe.is_some_and(probe_has_usable_size) {
            profile
        } else {
            fixed_canvas_profile(profile, max_canvas_short_edge)
        };
        let mut input = match prepared_input {
            Some(input) => input,
            None => {
                let src = source.ok_or(VideoError::Failed)?;
                source::Input::prepare(src, allow_loopback).await.map_err(|_| VideoError::Failed)?
            }
        };
        let input_args = if input.test {
            vec!["-re".into(), "-f".into(), "lavfi".into(), "-i".into(),
                format!("testsrc2=size={}x{}:rate={}", capture_profile.width, capture_profile.height, capture_profile.fps)]
        } else { std::mem::take(&mut input.args) };
        let mut args: Vec<String> = ["-hide_banner", "-loglevel", "error", "-nostdin", "-threads", "1", "-filter_threads", "1", "-max_alloc", "16777216"]
            .into_iter().map(str::to_owned).collect();
        args.extend(input_args);
        args.extend(["-an", "-sws_flags", "fast_bilinear", "-vf"].into_iter().map(str::to_owned));
        args.push(build_video_filter(capture_profile, probe));
        args.extend(["-threads:v", "1", "-pix_fmt", "yuv420p", "-f", "yuv4mpegpipe", "-flush_packets", "1", "pipe:1"].into_iter().map(str::to_owned));
        let mut capture = input.spawn_io(args).map_err(ffmpeg_spawn_error)?;
        let stdin = capture.stdin.take();
        let _feed = AbortOnDrop(tokio::spawn(async move { let _ = input.feed(stdin).await; }));
        let stdout = capture.stdout.take().ok_or(VideoError::Failed)?;
        let mut reader = BufReader::new(stdout);
        let mut header = Vec::new();
        tokio::time::timeout(CAPTURE_FIRST_FRAME_TIMEOUT, reader.read_until(b'\n', &mut header))
            .await.map_err(|_| VideoError::Failed)?.map_err(|_| VideoError::Failed)?;
        let (w_u32, h_u32) = parse_y4m_dimensions(&header).ok_or(VideoError::Failed)?;
        let (width, height) = (w_u32 as usize, h_u32 as usize);
        if width > capture_profile.width as usize || height > capture_profile.height as usize {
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

        enum FeedExit {
            Done,
            SwitchTo(Box<PreparedEncoder>),
        }

        {
            let mut m = encoder_metrics.lock().unwrap_or_else(|e| e.into_inner());
            m.encoder_restarts = 0u32;
        }
        let max_kbps: u32 = profile.bitrate.max(30u32);
        let capture_dims: (u32, u32) = (width as u32, height as u32);
        let initial_target = *target_rx.borrow();
        let mut enc_profile = initial_encoder_profile(capture_dims, initial_target.rung, max_kbps);
        let mut enc_level: u8 = initial_target.rung.id;
        let mut enc_restarts: u32 = 0u32;
        let mut prepared_next: Option<PreparedEncoder> = None;
        loop {
            let enc_profile_cur = enc_profile;
            let mut applied_pending: Option<(Profile, u8, u32)> = Some((enc_profile_cur, enc_level, enc_restarts));
            let (mut child, enc_stdin, mut stdout, init_buffer, init_frames, init_frames_written, need_header) =
                match prepared_next.take() {
                    Some(prep) => {
                        {
                            let mut m = encoder_metrics.lock().unwrap_or_else(|e| e.into_inner());
                            m.encoder_kbps = enc_profile_cur.bitrate;
                            m.encoder_fps = enc_profile_cur.fps;
                        }
                        (
                            prep.child,
                            prep.stdin,
                            prep.stdout,
                            prep.read_buffer,
                            prep.initial_frames,
                            prep.frames_written,
                            false,
                        )
                    }
                    None => {
                        first_key_sent.store(false, Ordering::Release);
                        let enc_args = persistent_encoder_args_for_input(enc_profile_cur, Some(capture_dims), encoder);
                        let mut child = tokio::process::Command::new(ffmpeg_bin())
                            .args(enc_args)
                            .stdin(Stdio::piped())
                            .stdout(Stdio::piped())
                            .stderr(Stdio::null())
                            .kill_on_drop(true)
                            .spawn()
                            .map_err(ffmpeg_spawn_error)?;
                        {
                            let mut m = encoder_metrics.lock().unwrap_or_else(|e| e.into_inner());
                            m.encoder_spawns = m.encoder_spawns.saturating_add(1u32);
                            m.encoder_kbps = enc_profile_cur.bitrate;
                            m.encoder_fps = enc_profile_cur.fps;
                        }
                        let stdin = child.stdin.take().ok_or(VideoError::Failed)?;
                        let stdout = child.stdout.take().ok_or(VideoError::Failed)?;
                        (child, stdin, stdout, Vec::with_capacity(65536), Vec::new(), 0u64, true)
                    }
                };
            let gop = persistent_encoder_gop(enc_profile_cur);
            let pending_pli: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
            let pli_notify = Arc::new(tokio::sync::Notify::new());
            let pli_fast_forward = Arc::new(AtomicBool::new(false));
            let is_suspended = Arc::new(AtomicBool::new(target_rx.borrow().suspended));

            let mut frames = raw_rx.clone();
            let mut target_rx_feed = target_rx.clone();
            let pli_notify_feed = Arc::clone(&pli_notify);
            let pending_pli_feed = Arc::clone(&pending_pli);
            let pli_fast_forward_feed = Arc::clone(&pli_fast_forward);
            let is_suspended_feed = Arc::clone(&is_suspended);
            let feed = async {
                let mut enc_stdin = enc_stdin;
                if need_header {
                    let enc_header = y4m_header_with_fps(&header, enc_profile_cur.fps);
                    enc_stdin.write_all(&enc_header).await.map_err(|_| VideoError::Failed)?;
                }
                let mut current_target = *target_rx_feed.borrow_and_update();
                is_suspended_feed.store(current_target.suspended, Ordering::Release);
                let mut latest_frame: Option<Arc<Vec<u8>>> = frames.borrow_and_update().clone();
                let mut target_open = true;
                let mut sent_first = !need_header;
                let mut frames_written = init_frames_written;
                let mut last_pli_burst: Option<Instant> = None;
                let mut pli_deferred = false;
                let mut restart_tracker = EncoderRestartTracker::default();
                let mut warmup_slot = WarmupSlot(None);
                let _ = restart_tracker.poll(
                    current_target,
                    enc_profile_cur,
                    capture_dims,
                    max_kbps,
                    Instant::now(),
                );
                let init_dur = frame_interval(feed_pacing_fps(enc_profile_cur));
                let mut pace = tokio::time::interval_at(tokio::time::Instant::now() + init_dur, init_dur);
                pace.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                let mut pli_retry = tokio::time::interval(Duration::from_millis(20));
                pli_retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                let mut mismatch_tick = tokio::time::interval(Duration::from_millis(500));
                mismatch_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

                if need_header {
                    if let Some(ref frame) = latest_frame {
                        if !current_target.suspended {
                            write_y4m_frame(
                                &mut enc_stdin,
                                frame,
                                width,
                                height,
                                effective_box_smooth_short_edge(current_target.rung),
                            )
                            .await?;
                            frames_written = frames_written.saturating_add(1u64);
                            sent_first = true;
                        }
                    }
                }

                loop {
                    tokio::select! {
                        raw_changed = frames.changed() => {
                            if raw_changed.is_err() {
                                warmup_slot.cancel();
                                drop(enc_stdin);
                                return Ok::<FeedExit, VideoError>(FeedExit::Done);
                            }
                            latest_frame = frames.borrow_and_update().clone();
                            if !sent_first && !current_target.suspended {
                                if let Some(ref frame) = latest_frame {
                                    write_y4m_frame(
                                        &mut enc_stdin,
                                        frame,
                                        width,
                                        height,
                                        effective_box_smooth_short_edge(current_target.rung),
                                    )
                                    .await?;
                                    frames_written = frames_written.saturating_add(1u64);
                                    sent_first = true;
                                    let dur = frame_interval(feed_pacing_fps(enc_profile_cur));
                                    pace = tokio::time::interval_at(tokio::time::Instant::now() + dur, dur);
                                    pace.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                                }
                            }
                        }
                        tgt_changed = target_rx_feed.changed(), if target_open => {
                            if tgt_changed.is_err() {
                                target_open = false;
                            } else {
                                let next_target = *target_rx_feed.borrow_and_update();
                                let was_suspended = current_target.suspended;
                                current_target = next_target;
                                is_suspended_feed.store(current_target.suspended, Ordering::Release);
                                {
                                    let mut m = encoder_metrics.lock().unwrap_or_else(|e| e.into_inner());
                                    m.active_rung = current_target.rung.id;
                                    m.target_kbps = current_target.rung.bitrate_kbps;
                                    m.target_fps = current_target.rung.fps;
                                    m.suspended = current_target.suspended;
                                }
                                if current_target.suspended
                                    || classify_encoder_mismatch(
                                        current_target.rung,
                                        enc_profile_cur,
                                        capture_dims,
                                        max_kbps,
                                    )
                                    .is_none()
                                {
                                    warmup_slot.cancel();
                                }
                                if warmup_slot.0.is_none() {
                                    if let Some(next_profile) = restart_tracker.poll(
                                        current_target,
                                        enc_profile_cur,
                                        capture_dims,
                                        max_kbps,
                                        Instant::now(),
                                    ) {
                                        {
                                            let mut m = encoder_metrics.lock().unwrap_or_else(|e| e.into_inner());
                                            m.encoder_spawns = m.encoder_spawns.saturating_add(1u32);
                                        }
                                        warmup_slot.0 = Some(tokio::spawn(warmup_encoder(
                                            next_profile,
                                            current_target.rung.id,
                                            capture_dims,
                                            header.clone(),
                                            raw_rx.clone(),
                                            generation,
                                            encoder,
                                            current_target.rung,
                                        )));
                                    }
                                }
                                if was_suspended && !current_target.suspended {
                                    if let Some(ref frame) = latest_frame {
                                        write_y4m_frame(
                                            &mut enc_stdin,
                                            frame,
                                            width,
                                            height,
                                            effective_box_smooth_short_edge(current_target.rung),
                                        )
                                        .await?;
                                        frames_written = frames_written.saturating_add(1u64);
                                        sent_first = true;
                                    }
                                }
                            }
                        }
                        _ = mismatch_tick.tick(), if restart_tracker.is_pending() && warmup_slot.0.is_none() => {
                            if let Some(next_profile) = restart_tracker.poll(
                                current_target,
                                enc_profile_cur,
                                capture_dims,
                                max_kbps,
                                Instant::now(),
                            ) {
                                {
                                    let mut m = encoder_metrics.lock().unwrap_or_else(|e| e.into_inner());
                                    m.encoder_spawns = m.encoder_spawns.saturating_add(1u32);
                                }
                                warmup_slot.0 = Some(tokio::spawn(warmup_encoder(
                                    next_profile,
                                    current_target.rung.id,
                                    capture_dims,
                                    header.clone(),
                                    raw_rx.clone(),
                                    generation,
                                    encoder,
                                    current_target.rung,
                                )));
                            }
                        }
                        warmup_res = async {
                            match warmup_slot.0.as_mut() {
                                Some(handle) => handle.await,
                                None => std::future::pending().await,
                            }
                        }, if warmup_slot.0.is_some() => {
                            warmup_slot.0 = None;
                            match warmup_res {
                                Ok(Ok(prepared)) => {
                                    drop(enc_stdin);
                                    return Ok::<FeedExit, VideoError>(FeedExit::SwitchTo(Box::new(prepared)));
                                }
                                _ => {
                                    restart_tracker.reset();
                                    let _ = restart_tracker.poll(
                                        current_target,
                                        enc_profile_cur,
                                        capture_dims,
                                        max_kbps,
                                        Instant::now(),
                                    );
                                }
                            }
                        }
                        _ = pace.tick(), if !current_target.suspended && latest_frame.is_some() => {
                            if let Some(ref frame) = latest_frame {
                                write_y4m_frame(
                                    &mut enc_stdin,
                                    frame,
                                    width,
                                    height,
                                    effective_box_smooth_short_edge(current_target.rung),
                                )
                                .await?;
                                frames_written = frames_written.saturating_add(1u64);
                                sent_first = true;
                            }
                        }
                        _ = pli_notify_feed.notified(), if !current_target.suspended && latest_frame.is_some() => {
                            let has_pending = pending_pli_feed
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .is_some();
                            if has_pending {
                                let now = Instant::now();
                                if last_pli_burst.is_none_or(|at| now.saturating_duration_since(at) >= PLI_IDR_COOLDOWN) {
                                    if let Some(ref frame) = latest_frame {
                                        write_pli_idr_burst(
                                            &mut enc_stdin,
                                            frame,
                                            (width, height),
                                            current_target,
                                            enc_profile_cur,
                                            gop,
                                            &mut frames_written,
                                            &mut sent_first,
                                            &mut last_pli_burst,
                                            &pli_fast_forward_feed,
                                            &mut pace,
                                            now,
                                        ).await?;
                                        pli_deferred = false;
                                    }
                                } else {
                                    pli_deferred = true;
                                }
                            }
                        }
                        _ = pli_retry.tick(), if pli_deferred && !current_target.suspended && latest_frame.is_some() => {
                            let has_pending = pending_pli_feed
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .is_some();
                            if !has_pending {
                                pli_deferred = false;
                            } else {
                                let now = Instant::now();
                                if last_pli_burst.is_none_or(|at| now.saturating_duration_since(at) >= PLI_IDR_COOLDOWN) {
                                    if let Some(ref frame) = latest_frame {
                                        write_pli_idr_burst(
                                            &mut enc_stdin,
                                            frame,
                                            (width, height),
                                            current_target,
                                            enc_profile_cur,
                                            gop,
                                            &mut frames_written,
                                            &mut sent_first,
                                            &mut last_pli_burst,
                                            &pli_fast_forward_feed,
                                            &mut pace,
                                            now,
                                        ).await?;
                                        pli_deferred = false;
                                    }
                                }
                            }
                        }
                    }
                }
            };

            let pending_pli_read = Arc::clone(&pending_pli);
            let pli_fast_forward_read = Arc::clone(&pli_fast_forward);
            let is_suspended_read = Arc::clone(&is_suspended);
            let read = async {
                for frame in init_frames {
                    if let Some((enc_w, enc_h)) = encoded_size(&frame.bytes) {
                        apply_encoded_size_and_profile(
                            source_info,
                            generation,
                            enc_w,
                            enc_h,
                            &mut applied_pending,
                        );
                    }
                    let key = frame.key;
                    if key {
                        first_key_sent.store(true, Ordering::Release);
                        pli_fast_forward_read.store(false, Ordering::Release);
                        let req_at = {
                            pending_pli_read
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .take()
                        };
                        if let Some(req_at) = req_at {
                            let ms = req_at
                                .elapsed()
                                .as_millis()
                                .min(u128::from(u32::MAX)) as u32;
                            let mut m = encoder_metrics.lock().unwrap_or_else(|e| e.into_inner());
                            m.last_pli_to_idr_ms = Some(ms);
                            m.pli_idr_count = m.pli_idr_count.saturating_add(1u64);
                        }
                    } else if pli_fast_forward_read.load(Ordering::Acquire) {
                        continue;
                    }
                    tx.send(frame).await.map_err(|_| VideoError::Failed)?;
                }
                let mut buffer = init_buffer;
                let mut chunk = [0u8; 65536];
                loop {
                    let was_suspended = is_suspended_read.load(Ordering::Acquire);
                    let n = match tokio::time::timeout(Duration::from_secs(10), stdout.read(&mut chunk)).await {
                        Ok(res) => res.map_err(|_| VideoError::Failed)?,
                        Err(_) => {
                            if was_suspended || is_suspended_read.load(Ordering::Acquire) {
                                continue;
                            }
                            return Err(VideoError::Failed);
                        }
                    };
                    buffer.extend_from_slice(&chunk[..n]);
                    for frame in access_units(&mut buffer, n == 0, generation) {
                        if let Some((enc_w, enc_h)) = encoded_size(&frame.bytes) {
                            apply_encoded_size_and_profile(
                                source_info,
                                generation,
                                enc_w,
                                enc_h,
                                &mut applied_pending,
                            );
                        }
                        let key = frame.key;
                        if key {
                            first_key_sent.store(true, Ordering::Release);
                            pli_fast_forward_read.store(false, Ordering::Release);
                            let req_at = {
                                pending_pli_read
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .take()
                            };
                            if let Some(req_at) = req_at {
                                let ms = req_at
                                    .elapsed()
                                    .as_millis()
                                    .min(u128::from(u32::MAX)) as u32;
                                let mut m = encoder_metrics.lock().unwrap_or_else(|e| e.into_inner());
                                m.last_pli_to_idr_ms = Some(ms);
                                m.pli_idr_count = m.pli_idr_count.saturating_add(1u64);
                            }
                        } else if pli_fast_forward_read.load(Ordering::Acquire) {
                            continue;
                        }
                        tx.send(frame).await.map_err(|_| VideoError::Failed)?;
                    }
                    if n == 0 {
                        return Ok::<(), VideoError>(());
                    }
                }
            };

            let encode = async { tokio::try_join!(feed, read).map(|(exit, ())| exit) };
            tokio::pin!(encode);
            let mut requests = key_req.subscribe();
            let mut request_open = true;
            let res = loop {
                tokio::select! {
                    result = &mut encode => break result,
                    changed = requests.changed(), if request_open => {
                        if changed.is_err() {
                            request_open = false;
                        } else if first_key_sent.load(Ordering::Acquire) {
                            {
                                let mut pending = pending_pli.lock().unwrap_or_else(|e| e.into_inner());
                                if pending.is_none() {
                                    *pending = Some(Instant::now());
                                }
                            }
                            pli_notify.notify_one();
                        }
                    }
                }
            };
            let _ = child.kill().await;
            let _ = child.wait().await;
            match res {
                Ok(FeedExit::Done) => break Ok(()),
                Ok(FeedExit::SwitchTo(prepared)) => {
                    enc_profile = prepared.profile;
                    enc_level = prepared.level;
                    enc_restarts = enc_restarts.saturating_add(1u32);
                    {
                        let mut m = encoder_metrics.lock().unwrap_or_else(|e| e.into_inner());
                        m.encoder_restarts = enc_restarts;
                    }
                    prepared_next = Some(*prepared);
                }
                Err(err) => break Err(err),
            }
        }
    }.await;
    (result, 0)
}

fn ffmpeg_spawn_error(err: std::io::Error) -> VideoError {
    if err.kind() == std::io::ErrorKind::NotFound { VideoError::FfmpegMissing } else { VideoError::Failed }
}

// Parse SPS geometry (including cropping) and optional VUI timing FPS from H.264 output.
fn encoded_sps_info(bytes: &[u8]) -> Option<(u32, u32, Option<f64>)> {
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
        fn vui_fps(&mut self) -> Option<f64> {
            if self.read(1)? == 0u32 {
                return None;
            }
            if self.read(1)? != 0u32 && self.read(8)? == 255u32 {
                self.read(16)?;
                self.read(16)?;
            }
            if self.read(1)? != 0u32 {
                self.read(1)?;
            }
            if self.read(1)? != 0u32 {
                self.read(3)?;
                self.read(1)?;
                if self.read(1)? != 0u32 {
                    self.read(8)?;
                    self.read(8)?;
                    self.read(8)?;
                }
            }
            if self.read(1)? != 0u32 {
                self.ue()?;
                self.ue()?;
            }
            if self.read(1)? != 0u32 {
                let num_units_in_tick: u32 = self.read(32)?;
                let time_scale: u32 = self.read(32)?;
                let _fixed_frame_rate_flag: u32 = self.read(1)?;
                if num_units_in_tick > 0u32 && time_scale > 0u32 {
                    return Some(f64::from(time_scale) / (2.0 * f64::from(num_units_in_tick)));
                }
            }
            None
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
    if width == 0u32 || height == 0u32 {
        return None;
    }
    let fps = b.vui_fps();
    Some((width, height, fps))
}

fn encoded_size(bytes: &[u8]) -> Option<(u32, u32)> {
    encoded_sps_info(bytes).map(|(w, h, _)| (w, h))
}

fn apply_encoded_size_and_profile(
    source_info: &Mutex<Option<(u64, super::media::VideoSourceInfo)>>,
    generation: u64,
    width: u32,
    height: u32,
    applied_pending: &mut Option<(Profile, u8, u32)>,
) {
    if let Some((_, info)) = source_info
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .filter(|(g, _)| *g == generation)
    {
        info.width = width;
        info.height = height;
        if !info.passthrough {
            if let Some((applied, level, restarts)) = applied_pending.take() {
                info.fps = applied.fps;
                info.kbps = Some(applied.bitrate);
                info.level = level;
                info.restarts = restarts;
                info.pli_restarts = 0u32;
            }
        }
    }
}

fn update_encoded_size(
    source_info: &Mutex<Option<(u64, super::media::VideoSourceInfo)>>,
    generation: u64,
    bytes: &[u8],
) {
    if let Some((width, height)) = encoded_size(bytes) {
        let mut none = None;
        apply_encoded_size_and_profile(source_info, generation, width, height, &mut none);
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_ffmpeg_once(
    source: Option<Source>,
    prepared_input: Option<source::Input>,
    profile: Profile,
    generation: u64,
    allow_loopback: bool,
    mode: VideoMode,
    probe: Option<&VideoProbe>,
    max_canvas_short_edge: Option<u32>,
    tx: &tokio_mpsc::Sender<VideoFrame>,
    first_key_sent: &AtomicBool,
    key_req: &KeyRequest,
    source_info: &Arc<Mutex<Option<(u64, super::media::VideoSourceInfo)>>>,
    target_rx: Option<watch::Receiver<ActiveEncoderTarget>>,
    encoder_metrics: Option<&Arc<Mutex<EncoderMetrics>>>,
) -> (Result<(), VideoError>, u64) {
    if let VideoMode::Transcode(encoder) = mode {
        if let (Some(target_rx), Some(encoder_metrics)) = (target_rx, encoder_metrics) {
            return run_transcoder(source, prepared_input, profile, generation, allow_loopback, encoder, probe,
                max_canvas_short_edge, tx, first_key_sent, key_req, source_info, target_rx, encoder_metrics).await;
        }
        return (Err(VideoError::Failed), 0u64);
    }
    let mut input = match prepared_input {
        Some(input) => input,
        None => {
            let Some(src) = source else { return (Err(VideoError::Failed), 0u64); };
            match source::Input::prepare(src, allow_loopback).await {
                Ok(input) => input,
                Err(()) => return (Err(VideoError::Failed), 0u64),
            }
        }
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
                update_encoded_size(source_info, generation, &frame.bytes);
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

fn browser_probe_for_size(width: u32, height: u32) -> VideoProbe {
    VideoProbe {
        codec_name: "mjpeg".to_owned(),
        profile: String::new(),
        has_b_frames: 0,
        width,
        height,
        fps: Some(super::browser_cam::FEED_FPS as f64),
        bit_rate_kbps: None,
        pix_fmt: None,
    }
}

fn should_reopen_browser_for_late_frame(
    dims: Option<(u32, u32)>,
    profile: Profile,
    canvas: Profile,
) -> Option<VideoProbe> {
    let (w, h) = dims?;
    let late_probe = browser_probe_for_size(w, h);
    if !probe_has_usable_size(&late_probe) {
        return None;
    }
    let (eff_w, eff_h) = effective_transcode_size(profile, Some(&late_probe));
    let canvas_w: u32 = (canvas.width & !1u32).max(2u32);
    let canvas_h: u32 = (canvas.height & !1u32).max(2u32);
    (eff_w < canvas_w || eff_h < canvas_h).then_some(late_probe)
}

#[allow(clippy::too_many_arguments)]
async fn encode(
    source: Source,
    profile: Profile,
    encoder: VideoEncoder,
    generation: u64,
    allow_loopback: bool,
    tx: &tokio_mpsc::Sender<VideoFrame>,
    source_info: &Arc<Mutex<Option<(u64, super::media::VideoSourceInfo)>>>,
    level: usize,
    use_bwe_rung_info: bool,
    max_canvas_short_edge: Option<u32>,
    first_key_sent: &AtomicBool,
    key_req: &KeyRequest,
    target_rx: watch::Receiver<ActiveEncoderTarget>,
    encoder_metrics: &Arc<Mutex<EncoderMetrics>>,
) -> Result<(), VideoError> {
    let passthrough_enabled = video_passthrough_enabled();
    let limits = passthrough_limits_from_env();
    let cache_key = probe_cache_key(&source);
    let mut source = Some(source);
    let mut prepared_input: Option<source::Input> = None;
    let browser_feed = match source.as_ref() {
        Some(Source::Browser(feed)) => Some(Arc::clone(feed)),
        _ => None,
    };
    let is_http = matches!(
        source.as_ref(),
        Some(Source::Network(url)) if matches!(url.scheme(), "http" | "https")
    );
    let (mut probe, passthrough_blocked) = if let Some(feed) = browser_feed.as_ref() {
        let probed = feed
            .wait_first_frame_dimensions()
            .await
            .map(|(w, h)| browser_probe_for_size(w, h));
        (probed, true)
    } else if is_http {
        let http_source = source.take().ok_or(VideoError::Failed)?;
        let mut input = source::Input::prepare(http_source, allow_loopback)
            .await
            .map_err(|_| VideoError::Failed)?;
        let probed = probe_http_first_frame(&mut input).await?;
        prepared_input = Some(input);
        (probed, true)
    } else if passthrough_enabled {
        if let Some(key) = cache_key {
            if let Some(cached) = probe_cache_get(&key) {
                cached
            } else {
                let probed = match source.as_ref().and_then(|s| s.replay().ok()) {
                    Some(replayed) => probe_source(replayed, allow_loopback).await,
                    None => None,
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

    let initial_target = *target_rx.borrow();
    let mut initial_info = resolved_source_info(mode, profile, probe.as_ref(), level, 0u32, 0u32);
    if mode != VideoMode::Passthrough && use_bwe_rung_info {
        apply_initial_bwe_rung_info(&mut initial_info, initial_target.rung);
    }
    *source_info.lock().unwrap_or_else(|e| e.into_inner()) = Some((generation, initial_info));

    if mode == VideoMode::Passthrough {
        let replayed = source.as_ref().ok_or(VideoError::Failed)?.replay().map_err(|_| VideoError::Failed)?;
        let (res, emitted) = run_ffmpeg_once(
            Some(replayed),
            None,
            profile,
            generation,
            allow_loopback,
            VideoMode::Passthrough,
            probe.as_ref(),
            None,
            tx,
            first_key_sent,
            key_req,
            source_info,
            None,
            None,
        )
        .await;
        if emitted == 0u64 && !tx.is_closed() && !matches!(res, Err(VideoError::FfmpegMissing)) {
            if let Some(key) = cache_key {
                probe_cache_block_passthrough(&key);
            }
            let fallback_mode = VideoMode::Transcode(encoder);
            let mut fallback_info = resolved_source_info(
                fallback_mode,
                profile,
                probe.as_ref(),
                level,
                0u32,
                0u32,
            );
            fallback_info.reason = Some("fallback_transcode");
            if use_bwe_rung_info {
                apply_initial_bwe_rung_info(&mut fallback_info, initial_target.rung);
            }
            *source_info.lock().unwrap_or_else(|e| e.into_inner()) = Some((
                generation,
                fallback_info,
            ));
            return run_ffmpeg_once(
                source.take(),
                None,
                profile,
                generation,
                allow_loopback,
                fallback_mode,
                probe.as_ref(),
                max_canvas_short_edge,
                tx,
                first_key_sent,
                key_req,
                source_info,
                Some(target_rx),
                Some(encoder_metrics),
            )
            .await
            .0;
        }
        return res;
    }

    let mut late_browser_feed = if probe.is_none() { browser_feed } else { None };
    let canvas = fixed_canvas_profile(profile, max_canvas_short_edge);
    loop {
        let run_input = prepared_input.take();
        let run_source = if run_input.is_some() {
            None
        } else if late_browser_feed.is_some() {
            Some(
                source
                    .as_ref()
                    .ok_or(VideoError::Failed)?
                    .replay()
                    .map_err(|_| VideoError::Failed)?,
            )
        } else {
            source.take()
        };
        let run_fut = run_ffmpeg_once(
            run_source,
            run_input,
            profile,
            generation,
            allow_loopback,
            mode,
            probe.as_ref(),
            max_canvas_short_edge,
            tx,
            first_key_sent,
            key_req,
            source_info,
            Some(target_rx.clone()),
            Some(encoder_metrics),
        );
        let Some(feed) = late_browser_feed.take() else {
            return run_fut.await.0;
        };
        let next_probe = {
            tokio::pin!(run_fut);
            let mut dims_rx = feed.subscribe_frame_dimensions();
            let mut late_pending = true;
            loop {
                let current_dims = if late_pending {
                    *dims_rx.borrow_and_update()
                } else {
                    None
                };
                if let Some((w, h)) = current_dims {
                    let candidate = browser_probe_for_size(w, h);
                    if probe_has_usable_size(&candidate) {
                        late_pending = false;
                        if let Some(next_probe) =
                            should_reopen_browser_for_late_frame(Some((w, h)), profile, canvas)
                        {
                            break next_probe;
                        }
                    }
                }
                tokio::select! {
                    res = &mut run_fut => return res.0,
                    changed = dims_rx.changed(), if late_pending => {
                        if changed.is_err() {
                            late_pending = false;
                        }
                    }
                }
            }
        };
        probe = Some(next_probe);
    }
}
pub const DEFAULT_SNAPSHOT_HOLD: Duration = Duration::from_secs(15);
const MAX_STREAM_VIEWERS: usize = 2;
const MAX_RAW_VIEWERS: usize = 4;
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
    raw_viewers: usize,
    snapshot_until: Option<Instant>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DecodeTrigger {
    Viewers(usize),
    Snapshot,
}

#[derive(Clone, Debug)]
pub struct RawVideoFrame {
    pub codec: u8,
    pub key: bool,
    pub timestamp_90k: u32,
    pub annexb: Arc<Vec<u8>>,
}

pub struct Pictures {
    latest: Mutex<Option<VideoPicture>>,
    pub output: tokio::sync::watch::Sender<Option<VideoPicture>>,
    generation: AtomicU64,
    closed: AtomicBool,
    closed_tx: tokio::sync::watch::Sender<bool>,
    raw_tx: tokio::sync::broadcast::Sender<RawVideoFrame>,
    raw_gop: Mutex<Vec<RawVideoFrame>>,
    raw_gop_truncated: AtomicBool,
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
        let (raw_tx, _) = tokio::sync::broadcast::channel(64);
        Arc::new(Self {
            latest: Mutex::new(None),
            output,
            generation: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            closed_tx: tokio::sync::watch::channel(false).0,
            raw_tx,
            raw_gop: Mutex::new(Vec::new()),
            raw_gop_truncated: AtomicBool::new(false),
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
        self.raw_gop
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.raw_gop_truncated.store(false, Ordering::Release);
        self.wake.notify_one();
    }

    pub fn push_raw(&self, frame: RawVideoFrame) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        let mut gop = self.raw_gop.lock().unwrap_or_else(|e| e.into_inner());
        if frame.key {
            gop.clear();
            if frame.annexb.len() <= MAX_GOP {
                self.raw_gop_truncated.store(false, Ordering::Release);
                gop.push(frame.clone());
            } else {
                self.raw_gop_truncated.store(true, Ordering::Release);
            }
        } else if !gop.is_empty()
            && !self.raw_gop_truncated.load(Ordering::Acquire)
            && gop.first().is_some_and(|f| f.codec == frame.codec)
        {
            let total_bytes: usize = gop.iter().map(|f| f.annexb.len()).sum();
            if gop.len() < 60usize
                && total_bytes.saturating_add(frame.annexb.len()) <= MAX_GOP
            {
                gop.push(frame.clone());
            } else {
                self.raw_gop_truncated.store(true, Ordering::Release);
            }
        }
        let _ = self.raw_tx.send(frame);
    }

    pub fn subscribe_raw(
        &self,
    ) -> (
        Vec<RawVideoFrame>,
        tokio::sync::broadcast::Receiver<RawVideoFrame>,
        tokio::sync::watch::Receiver<bool>,
    ) {
        let gop = self.raw_gop.lock().unwrap_or_else(|e| e.into_inner());
        let snapshot = if self.closed.load(Ordering::Acquire) {
            Vec::new()
        } else {
            gop.clone()
        };
        (
            snapshot,
            self.raw_tx.subscribe(),
            self.closed_tx.subscribe(),
        )
    }

    pub fn subscribe_raw_viewer(self: &Arc<Self>) -> Option<super::media::RawVideoViewer> {
        {
            let mut state = self.viewer_state.lock().unwrap_or_else(|e| e.into_inner());
            if self.closed.load(Ordering::Acquire) || state.raw_viewers >= MAX_RAW_VIEWERS {
                return None;
            }
            state.raw_viewers += 1;
        }
        let (snapshot, rx, closed_rx) = self.subscribe_raw();
        let pictures = Arc::downgrade(self);
        Some(super::media::RawVideoViewer::with_on_drop(
            snapshot,
            rx,
            closed_rx,
            Some(Box::new(move || {
                let Some(pictures) = pictures.upgrade() else { return };
                let mut st = pictures
                    .viewer_state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                st.raw_viewers = st.raw_viewers.saturating_sub(1);
            })),
        ))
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
        assert!(no_probe.windows(2).any(|w|w==["-vf","scale=640:360:force_original_aspect_ratio=decrease:force_divisible_by=2,pad=640:360:(ow-iw)/2:(oh-ih)/2,setsar=1,fps=15,format=yuv420p"]));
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
                reason: Some("init"),
                target_level: None,
                target_kbps: None,
                target_fps: None,
                target_tier: None,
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
                reason: Some("init"),
                target_level: None,
                target_kbps: None,
                target_fps: None,
                target_tier: None,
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
                reason: Some("init"),
                target_level: None,
                target_kbps: None,
                target_fps: None,
                target_tier: None,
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
                reason: Some("init"),
                target_level: None,
                target_kbps: None,
                target_fps: None,
                target_tier: None,
            }
        );

        let expected_transcode = super::super::media::VideoSourceInfo {
            passthrough: false,
            width: 0u32,
            height: 0u32,
            fps: 15u32,
            kbps: Some(300u32),
            level: 2u8,
            restarts: 3u32,
            pli_restarts: 1u32,
            reason: Some("init"),
            target_level: None,
            target_kbps: None,
            target_fps: None,
            target_tier: None,
        };
        assert_eq!(
            resolved_source_info(VideoMode::Passthrough, profile, None, 2, 3, 1),
            expected_transcode
        );
        assert_eq!(
            resolved_source_info(VideoMode::Transcode(VideoEncoder::Libx264), profile, Some(&probe), 2, 3, 1),
            expected_transcode
        );
        assert_eq!(
            resolved_source_info(VideoMode::Transcode(VideoEncoder::H264VideoToolbox), profile, None, 2, 3, 1),
            expected_transcode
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
                width: 0u32,
                height: 0u32,
                fps: 24u32,
                kbps: Some(900u32),
                level: 0u8,
                restarts: 1u32,
                pli_restarts: 1u32,
                reason: Some("init"),
                target_level: None,
                target_kbps: None,
                target_fps: None,
                target_tier: None,
            }
        );
        assert_eq!(effective_transcode_size(large_profile, Some(&smaller_probe)), (640u32, 360u32));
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
        assert!(x264.windows(2).any(|w| w == ["-b:v", "2500k"]));
        assert!(x264.windows(2).any(|w| w == ["-maxrate", "2500k"]));
        assert!(x264.windows(2).any(|w| w == ["-bufsize", "5000k"]));
        assert!(x264.windows(2).any(|w| w == ["-g", "72"]));
        assert!(x264.windows(2).any(|w| w == ["-keyint_min", "36"]));

        let vt = source_args_for(input, profile, VideoEncoder::H264VideoToolbox);
        assert!(vt.windows(2).any(|w| w == ["-b:v", "2500k"]));
        assert!(vt.windows(2).any(|w| w == ["-maxrate", "2500k"]));
        assert!(vt.windows(2).any(|w| w == ["-bufsize", "5000k"]));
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
                bitrate: 2500,
            }
        );

        let max_kbps = Profile::from_settings(&serde_json::json!({
            "video": { "bitrate_kbps": 2500 }
        }))
        .unwrap();
        assert_eq!(max_kbps.bitrate, 2500);

        let min_kbps = Profile::from_settings(&serde_json::json!({
            "video": { "bitrate_kbps": 50 }
        }))
        .unwrap();
        assert_eq!(min_kbps.bitrate, 50);

        assert!(Profile::from_settings(&serde_json::json!({
            "video": { "bitrate_kbps": 2501 }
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
    fn build_video_filter_without_probe_fixes_output_canvas_with_scale_and_pad() {
        let profile = Profile {
            width: 1280,
            height: 720,
            fps: 24,
            bitrate: 900,
        };
        let expected = "scale=1280:720:force_original_aspect_ratio=decrease:force_divisible_by=2,pad=1280:720:(ow-iw)/2:(oh-ih)/2,setsar=1,fps=24,format=yuv420p";
        assert_eq!(build_video_filter(profile, None), expected);
        let tiny_probe = VideoProbe {
            codec_name: "mjpeg".into(),
            profile: String::new(),
            has_b_frames: 0,
            width: 64,
            height: 36,
            fps: Some(20.0),
            bit_rate_kbps: None,
            pix_fmt: None,
        };
        assert_eq!(build_video_filter(profile, Some(&tiny_probe)), expected);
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
        let encoder_metrics = Arc::new(Mutex::new(EncoderMetrics::default()));
        let task = tokio::spawn(source_with_bwe(
            Source::Test,
            profile,
            1u64,
            false,
            tx,
            feedback,
            source_info.clone(),
            key_req.clone(),
            None,
            encoder_metrics.clone(),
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
        assert_eq!(info.1.restarts, 0u32);
        assert_eq!(info.1.pli_restarts, 0u32);

        let metrics = *encoder_metrics.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(metrics.encoder_spawns, 1u32);
        assert_eq!(metrics.encoder_restarts, 0u32);
        assert!(metrics.last_pli_to_idr_ms.is_some(), "expected PLI-to-IDR latency metric");
        assert!(metrics.pli_idr_count >= 1u64);

        task.abort();
        let _ = task.await;
    }

    #[test]
    fn bandwidth_profile_manager_sw_9_and_hw_16_rungs_and_hysteresis() {
        assert_eq!(SW_BANDWIDTH_PROFILES.len(), 19);
        assert_eq!(HW_BANDWIDTH_PROFILES.len(), 19);
        assert_eq!(SW_BANDWIDTH_PROFILES[0], BandwidthProfile { id: 1, bitrate_kbps: 30, fps: 8, short_edge: 240, audio_kbps: 32 });
        assert_eq!(SW_BANDWIDTH_PROFILES[8], BandwidthProfile { id: 9, bitrate_kbps: 800, fps: 24, short_edge: 540, audio_kbps: 64 });
        assert_eq!(SW_BANDWIDTH_PROFILES[12], BandwidthProfile { id: 13, bitrate_kbps: 1200, fps: 24, short_edge: 0, audio_kbps: 64 });
        assert_eq!(SW_BANDWIDTH_PROFILES[15], BandwidthProfile { id: 16, bitrate_kbps: 1500, fps: 24, short_edge: 0, audio_kbps: 64 });
        assert_eq!(SW_BANDWIDTH_PROFILES[18], BandwidthProfile { id: 19, bitrate_kbps: 2500, fps: 24, short_edge: 0, audio_kbps: 64 });
        assert_eq!(HW_BANDWIDTH_PROFILES[9], BandwidthProfile { id: 10, bitrate_kbps: 900, fps: 30, short_edge: 540, audio_kbps: 64 });
        assert_eq!(HW_BANDWIDTH_PROFILES[12], BandwidthProfile { id: 13, bitrate_kbps: 1200, fps: 30, short_edge: 0, audio_kbps: 64 });
        assert_eq!(HW_BANDWIDTH_PROFILES[15], BandwidthProfile { id: 16, bitrate_kbps: 1500, fps: 30, short_edge: 0, audio_kbps: 64 });
        assert_eq!(HW_BANDWIDTH_PROFILES[18], BandwidthProfile { id: 19, bitrate_kbps: 2500, fps: 30, short_edge: 0, audio_kbps: 64 });

        let t0 = Instant::now();
        let mut sw = BandwidthProfileManager::new(false, 800, 800);
        assert_eq!(sw.current().id, 9u8);
        // No instant drop on deficit: requires 3s continuous deficit below cur.bitrate_kbps.
        assert_eq!(sw.estimate(650, t0), None);
        assert_eq!(sw.estimate(550, t0 + Duration::from_secs(1)), None);
        assert_eq!(sw.estimate(550, t0 + Duration::from_secs(2)), None);
        let down1 = sw.estimate(550, t0 + Duration::from_secs(3)).expect("expected downgrade after 3s deficit");
        assert_eq!(down1.id, 6u8);
        assert_eq!(down1.bitrate_kbps, 500u32);
        // Second downgrade also requires 3s continuous deficit.
        assert_eq!(sw.estimate(80, t0 + Duration::from_secs(4)), None);
        assert_eq!(sw.estimate(80, t0 + Duration::from_secs(6)), None);
        let down2 = sw.estimate(80, t0 + Duration::from_secs(7)).expect("expected second downgrade after 3s deficit");
        assert_eq!(down2.id, 1u8);
        assert_eq!(down2.bitrate_kbps, 30u32);

        // Same-tier upgrade (x1.5 cap): requires >= next.bitrate_kbps for >= 2 samples AND >= 5s.
        let t_up = t0 + Duration::from_secs(8);
        assert_eq!(sw.estimate(1000, t_up), None);
        assert_eq!(sw.estimate(1000, t_up + Duration::from_secs(4)), None);
        let up1 = sw.estimate(1000, t_up + Duration::from_secs(5)).expect("expected same-tier upgrade after 5s");
        assert_eq!(up1.id, 2u8);
        assert_eq!(up1.bitrate_kbps, 100u32);

        // Low-rung guard: <= 200 kbps also requires 3s continuous deficit (no 0s instant drop).
        let mut low = BandwidthProfileManager::new(false, 200, 800);
        assert_eq!(low.current().id, 3u8);
        assert_eq!(low.estimate(150, t0), None);
        assert_eq!(low.estimate(150, t0 + Duration::from_secs(2)), None);
        let low_down = low.estimate(150, t0 + Duration::from_secs(3)).expect("low rung must step down after 3s deficit");
        assert_eq!(low_down.id, 2u8);

        // SW & HW 19 rungs up to 2500 kbps (same-tier upgrade requires 5s hold).
        let mut sw_top = BandwidthProfileManager::new(false, 2100, 2500);
        assert_eq!(sw_top.current().id, 18u8);
        assert_eq!(sw_top.estimate(2500, t0), None);
        assert_eq!(sw_top.estimate(2500, t0 + Duration::from_secs(4)), None);
        let sw_max = sw_top.estimate(2500, t0 + Duration::from_secs(5)).expect("SW should reach rung 19");
        assert_eq!(sw_max.id, 19u8);
        assert_eq!(sw_max.bitrate_kbps, 2500u32);
        assert_eq!(sw_max.fps, 24u32);
        assert_eq!(sw_max.short_edge, 0u32);

        let mut hw = BandwidthProfileManager::new(true, 1400, 1500);
        assert_eq!(hw.current().id, 15u8);
        assert_eq!(hw.estimate(1500, t0), None);
        assert_eq!(hw.estimate(1500, t0 + Duration::from_secs(4)), None);
        let top16 = hw.estimate(1500, t0 + Duration::from_secs(5)).expect("HW should reach rung 16");
        assert_eq!(top16.id, 16u8);
        assert_eq!(top16.bitrate_kbps, 1500u32);
        assert_eq!(top16.short_edge, 0u32);

        let mut hw_top = BandwidthProfileManager::new(true, 2100, 2500);
        assert_eq!(hw_top.current().id, 18u8);
        assert_eq!(hw_top.estimate(2500, t0), None);
        assert_eq!(hw_top.estimate(2500, t0 + Duration::from_secs(4)), None);
        let top19 = hw_top.estimate(2500, t0 + Duration::from_secs(5)).expect("HW should reach rung 19");
        assert_eq!(top19.id, 19u8);
        assert_eq!(top19.bitrate_kbps, 2500u32);
        assert_eq!(top19.fps, 30u32);
        assert_eq!(top19.short_edge, 0u32);
    }

    #[test]
    fn persistent_encoder_controller_handles_pli_and_bitrate_changes_with_zero_restarts() {
        struct MockBackend {
            spawns: u32,
            commands: Vec<EncoderCommand>,
        }
        impl VideoEncoderBackend for MockBackend {
            fn apply(&mut self, cmd: EncoderCommand) -> Result<(), VideoError> {
                self.commands.push(cmd);
                Ok(())
            }
            fn spawn_count(&self) -> u32 {
                self.spawns
            }
        }

        let backend = MockBackend { spawns: 1u32, commands: Vec::new() };
        let mut ctrl = PersistentEncoderController::new(backend, SW_BANDWIDTH_PROFILES[6]);
        let req_at = Instant::now();
        ctrl.handle(EncoderCommand::UpdateProfile(SW_BANDWIDTH_PROFILES[3])).unwrap();
        ctrl.handle(EncoderCommand::ForceIdr { requested_at: req_at }).unwrap();
        ctrl.on_encoded_frame(true, req_at + Duration::from_millis(45));
        ctrl.handle(EncoderCommand::SetSuspended(true)).unwrap();
        assert!(ctrl.metrics().suspended);
        ctrl.handle(EncoderCommand::SetSuspended(false)).unwrap();
        ctrl.handle(EncoderCommand::UpdateProfile(SW_BANDWIDTH_PROFILES[8])).unwrap();

        let metrics = ctrl.metrics();
        assert_eq!(metrics.encoder_spawns, 1u32);
        assert_eq!(metrics.encoder_restarts, 0u32);
        assert_eq!(metrics.last_pli_to_idr_ms, Some(45u32));
        assert_eq!(metrics.pli_idr_count, 1u64);
        assert_eq!(metrics.active_rung, 9u8);
        assert_eq!(metrics.target_kbps, 800u32);
        assert_eq!(metrics.target_fps, 24u32);
        assert!(!metrics.suspended);
        assert_eq!(ctrl.backend().commands.len(), 5usize);
    }

    #[test]
    fn downscale_detail_yuv420p_preserves_dimensions_and_smooths_blocks() {
        let w = 16usize;
        let h = 16usize;
        let y_len = w * h;
        let uv_len = (w / 2) * (h / 2);
        let mut src = vec![0u8; y_len + 2 * uv_len];
        for y in 0..h {
            for x in 0..w {
                src[y * w + x] = if (x + y) % 2 == 0 { 0u8 } else { 200u8 };
            }
        }
        for y in 0..(h / 2) {
            for x in 0..(w / 2) {
                let idx = y * (w / 2) + x;
                src[y_len + idx] = if (x + y) % 2 == 0 { 40u8 } else { 200u8 };
                src[y_len + uv_len + idx] = 128u8;
            }
        }

        let no_op = downscale_detail_yuv420p(&src, w, h, 0);
        assert!(matches!(no_op, std::borrow::Cow::Borrowed(_)));
        let no_op2 = downscale_detail_yuv420p(&src, w, h, 16);
        assert!(matches!(no_op2, std::borrow::Cow::Borrowed(_)));

        let out = downscale_detail_yuv420p(&src, w, h, 8);
        assert_eq!(out.len(), src.len());
        assert!(out[..y_len].iter().all(|&v| v == 100u8));
        assert!(out[y_len..y_len + uv_len].iter().all(|&v| v == 120u8));
        assert!(out[y_len + uv_len..].iter().all(|&v| v == 128u8));

        // Non-multiple dimensions must not panic and must preserve buffer length.
        let odd_w = 18usize;
        let odd_h = 14usize;
        let odd_src = vec![90u8; odd_w * odd_h * 3 / 2];
        let odd_out = downscale_detail_yuv420p(&odd_src, odd_w, odd_h, 5);
        assert_eq!(odd_out.len(), odd_src.len());
        assert!(odd_out.iter().all(|&v| v == 90u8));
    }

    #[test]
    fn pictures_subscribe_raw_replays_gop_with_zero_ffmpeg_spawns() {
        let pictures = Pictures::new();
        pictures.push_raw(RawVideoFrame {
            codec: 0u8,
            key: true,
            timestamp_90k: 90_000u32,
            annexb: Arc::new(vec![0u8, 0u8, 0u8, 1u8, 0x67u8]),
        });
        pictures.push_raw(RawVideoFrame {
            codec: 0u8,
            key: false,
            timestamp_90k: 93_000u32,
            annexb: Arc::new(vec![0u8, 0u8, 0u8, 1u8, 0x41u8]),
        });
        pictures.push_raw(RawVideoFrame {
            codec: 0u8,
            key: false,
            timestamp_90k: 96_000u32,
            annexb: Arc::new(vec![0u8, 0u8, 0u8, 1u8, 0x41u8]),
        });

        let (snapshot, mut raw_rx, closed_rx) = pictures.subscribe_raw();
        assert_eq!(snapshot.len(), 3usize);
        assert!(snapshot[0].key);
        assert_eq!(snapshot[0].timestamp_90k, 90_000u32);
        assert!(!snapshot[1].key);
        assert!(!snapshot[2].key);
        assert!(!*closed_rx.borrow());
        assert_eq!(pictures.viewer_count(), 0usize);
        assert!(!pictures.is_decoding());
        assert_eq!(pictures.total_spawns.load(Ordering::Acquire), 0usize);
        assert_eq!(pictures.active_runners.load(Ordering::Acquire), 0usize);

        // Next keyframe resets GOP snapshot and broadcasts live frame.
        pictures.push_raw(RawVideoFrame {
            codec: 0u8,
            key: true,
            timestamp_90k: 180_000u32,
            annexb: Arc::new(vec![0u8, 0u8, 0u8, 1u8, 0x65u8]),
        });
        let live = raw_rx.try_recv().expect("expected live raw frame");
        assert!(live.key);
        assert_eq!(live.timestamp_90k, 180_000u32);
        let (snapshot2, _, _) = pictures.subscribe_raw();
        assert_eq!(snapshot2.len(), 1usize);

        pictures.clear();
        let (snapshot3, _, _) = pictures.subscribe_raw();
        assert!(snapshot3.is_empty());

        pictures.close();
        assert!(*closed_rx.borrow());
    }

    #[test]
    fn encoded_sps_reports_unprobed_geometry_and_preserves_padding() {
        let profile = Profile { width: 1280, height: 720, fps: 24, bitrate: 900 };
        for (width, height, probed_expected) in [
            (64u32, 36u32, (1280u32, 720u32)),
            (640u32, 360u32, (640u32, 360u32)),
            (480u32, 640u32, (480u32, 640u32)),
            (1920u32, 1440u32, (1280u32, 720u32)),
        ] {
            let probe = VideoProbe { codec_name: "mjpeg".into(), profile: String::new(), has_b_frames: 0,
                width, height, fps: Some(24.0), bit_rate_kbps: None, pix_fmt: None };
            for measured in [None, Some(&probe)] {
                let expected = if measured.is_none() { (1280u32, 720u32) } else { probed_expected };
                let mut args = source_args_for_mode(
                    vec!["-f".into(), "lavfi".into(), "-i".into(), format!("testsrc2=size={width}x{height}:rate=24:duration=0.15")],
                    profile, VideoMode::Transcode(VideoEncoder::Libx264), measured);
                args.splice(args.len()-1..args.len()-1, ["-frames:v".into(), "2".into()]);
                let output = std::process::Command::new(ffmpeg_bin()).args(args).output().expect("FFmpeg required");
                assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
                assert_eq!(encoded_size(&output.stdout), Some(expected), "source={width}x{height}, probe={}", measured.is_some());
                let info = Mutex::new(Some((7u64, resolved_source_info(VideoMode::Transcode(VideoEncoder::Libx264), profile, measured, 0, 0, 0))));
                update_encoded_size(&info, 7u64, &output.stdout);
                let actual = info.lock().unwrap().unwrap().1;
                assert_eq!((actual.width, actual.height), expected);
                info.lock().unwrap().as_mut().unwrap().1.width = 123u32;
                update_encoded_size(&info, 8u64, &output.stdout); // stale generations cannot overwrite live info
                assert_eq!(info.lock().unwrap().unwrap().1.width, 123u32);
            }
        }
        // Passthrough mode also updates width/height from actual output SPS when active generation matches.
        let mut pt_args = source_args_for_mode(
            vec!["-f".into(), "lavfi".into(), "-i".into(), "testsrc2=size=640x360:rate=24:duration=0.15".into()],
            profile, VideoMode::Transcode(VideoEncoder::Libx264), None);
        pt_args.splice(pt_args.len()-1..pt_args.len()-1, ["-frames:v".into(), "2".into()]);
        let pt_out = std::process::Command::new(ffmpeg_bin()).args(pt_args).output().expect("FFmpeg required");
        assert!(pt_out.status.success(), "{}", String::from_utf8_lossy(&pt_out.stderr));
        let pt_probe = VideoProbe {
            codec_name: "h264".into(),
            profile: "Baseline".into(),
            has_b_frames: 0,
            width: 640,
            height: 360,
            fps: Some(24.0),
            bit_rate_kbps: Some(400),
            pix_fmt: Some("yuv420p".into()),
        };
        let pt_info = Mutex::new(Some((9u64, resolved_source_info(VideoMode::Passthrough, profile, Some(&pt_probe), 0, 0, 0))));
        update_encoded_size(&pt_info, 9u64, &pt_out.stdout);
        let pt_actual = pt_info.lock().unwrap().unwrap().1;
        assert_eq!((pt_actual.width, pt_actual.height), (1280u32, 720u32));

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

    #[test]
    fn bwe_zero_without_feedback_does_not_downgrade_rung() {
        let mut mgr = BandwidthProfileManager::new(false, 800u32, 800u32);
        let mut current = ActiveEncoderTarget {
            rung: mgr.current(),
            suspended: false,
        };
        let t0 = Instant::now();
        let sentinel = BandwidthTarget {
            target_kbps: 0u32,
            suspended: false,
        };
        assert_eq!(apply_bwe_target(Some(&mut mgr), &mut current, sentinel, false, t0), None);
        assert_eq!(current.rung.id, 9u8);
        assert_eq!(current.rung.fps, 24u32);

        let real_low = BandwidthTarget {
            target_kbps: 200u32,
            suspended: false,
        };
        assert_eq!(
            apply_bwe_target(Some(&mut mgr), &mut current, real_low, true, t0 + Duration::from_secs(1)),
            None
        );
        assert_eq!(
            apply_bwe_target(Some(&mut mgr), &mut current, real_low, true, t0 + Duration::from_secs(3)),
            None
        );
        assert_eq!(
            apply_bwe_target(Some(&mut mgr), &mut current, real_low, true, t0 + Duration::from_secs(4)),
            Some("bwe_down")
        );
        assert_eq!(current.rung.id, 3u8);
        assert!(!current.suspended);

        let suspend_target = BandwidthTarget {
            target_kbps: 0u32,
            suspended: true,
        };
        assert_eq!(
            apply_bwe_target(Some(&mut mgr), &mut current, suspend_target, true, t0 + Duration::from_secs(5)),
            Some("bwe_suspend")
        );
        assert!(current.suspended);
        assert_eq!(current.rung.id, 3u8);
    }

    #[test]
    fn pli_flush_frame_counts_reaches_and_flushes_next_idr_for_every_position() {
        assert_eq!(pli_flush_frame_counts(0u64, 12u32), (0u64, 2u64));
        assert_eq!(pli_flush_frame_counts(1u64, 12u32), (0u64, 1u64));
        assert_eq!(pli_flush_frame_counts(2u64, 12u32), (10u64, 12u64));
        assert_eq!(pli_flush_frame_counts(11u64, 12u32), (1u64, 3u64));
        assert_eq!(pli_flush_frame_counts(12u64, 12u32), (0u64, 2u64));
        assert_eq!(pli_flush_frame_counts(13u64, 12u32), (0u64, 1u64));
        assert_eq!(pli_flush_frame_counts(14u64, 12u32), (10u64, 12u64));

        for fw in 0u64..14u64 {
            let (filler, total) = pli_flush_frame_counts(fw, 7u32);
            assert_eq!((fw + total) % 7u64, 2u64);
            assert!(filler <= 5u64);
        }
    }

    #[test]
    fn persistent_encoder_gop_and_args_use_2s_gop_2_threads_and_cbr_vbv() {
        assert_eq!(persistent_encoder_gop(Profile { width: 640, height: 360, fps: 8, bitrate: 300 }), 24u32);
        assert_eq!(persistent_encoder_gop(Profile { width: 640, height: 360, fps: 15, bitrate: 300 }), 30u32);
        assert_eq!(persistent_encoder_gop(Profile { width: 640, height: 360, fps: 24, bitrate: 600 }), 48u32);
        assert_eq!(persistent_encoder_gop(Profile { width: 640, height: 360, fps: 30, bitrate: 800 }), 60u32);
        assert_eq!(persistent_encoder_gop(Profile { width: 640, height: 360, fps: 60, bitrate: 800 }), 60u32);

        let args = persistent_encoder_args(
            Profile { width: 640, height: 360, fps: 24, bitrate: 600 },
            VideoEncoder::Libx264,
        );
        assert!(args.windows(2).any(|w| w == ["-threads", "2"]));
        assert!(args.windows(2).any(|w| w == ["-preset", "superfast"]));
        assert!(!args.iter().any(|a| a == "-crf"));
        assert!(args.windows(2).any(|w| w == ["-b:v", "600k"]));
        assert!(args.windows(2).any(|w| w == ["-maxrate", "600k"]));
        assert!(args.windows(2).any(|w| w == ["-bufsize", "300k"]));
        assert!(args.windows(2).any(|w| w == ["-g", "48"]));
        assert!(args.windows(2).any(|w| w == [
            "-x264-params",
            "aud=1:repeat-headers=1:vbv-maxrate=600:vbv-bufsize=300",
        ]));

        let low_args = persistent_encoder_args(
            Profile { width: 320, height: 180, fps: 15, bitrate: 80 },
            VideoEncoder::Libx264,
        );
        assert!(low_args.windows(2).any(|w| w == ["-bufsize", "60k"]));
    }

    #[test]
    fn effective_box_smooth_short_edge_and_bitrate_mismatch_helpers() {
        for rung in &SW_BANDWIDTH_PROFILES[..3] {
            assert_eq!(effective_box_smooth_short_edge(*rung), 240usize);
        }
        for rung in &SW_BANDWIDTH_PROFILES[3..] {
            assert_eq!(effective_box_smooth_short_edge(*rung), 0usize);
        }
        assert_eq!(
            effective_box_smooth_short_edge(BandwidthProfile {
                id: 1,
                bitrate_kbps: 100,
                fps: 10,
                short_edge: 0,
                audio_kbps: 32,
            }),
            0usize
        );

        assert!(bitrate_severely_mismatched(350u32, 800u32, 800u32));
        assert!(!bitrate_severely_mismatched(500u32, 800u32, 800u32));
        assert!(bitrate_severely_mismatched(600u32, 350u32, 800u32));
        assert!(!bitrate_severely_mismatched(450u32, 350u32, 800u32));
    }

    #[test]
    fn fixed_canvas_profile_and_tiny_probe_guard() {
        let p720 = Profile { width: 1280, height: 720, fps: 24, bitrate: 900 };
        assert_eq!(fixed_canvas_profile(p720, Some(360u32)), Profile { width: 640, height: 360, ..p720 });
        assert_eq!(fixed_canvas_profile(p720, None), p720);
        assert_eq!(fixed_canvas_profile(p720, Some(0u32)), p720);
        assert_eq!(fixed_canvas_profile(p720, Some(240u32)), Profile { width: 426, height: 240, ..p720 });

        let p320 = Profile { width: 320, height: 180, fps: 15, bitrate: 200 };
        assert_eq!(fixed_canvas_profile(p320, Some(240u32)), p320);

        let portrait = Profile { width: 720, height: 1280, fps: 24, bitrate: 900 };
        assert_eq!(fixed_canvas_profile(portrait, Some(360u32)), Profile { width: 360, height: 640, ..portrait });

        let odd = Profile { width: 641, height: 361, fps: 24, bitrate: 500 };
        assert_eq!(fixed_canvas_profile(odd, None), Profile { width: 640, height: 360, ..odd });

        assert_eq!(BandwidthProfileManager::new(false, 700u32, 700u32).max_profile().short_edge, 360u32);
        assert_eq!(BandwidthProfileManager::new(true, 700u32, 700u32).max_profile().short_edge, 360u32);
        assert_eq!(BandwidthProfileManager::new(false, 800u32, 900u32).max_profile().short_edge, 540u32);
        assert_eq!(BandwidthProfileManager::new(true, 900u32, 900u32).max_profile().short_edge, 540u32);
        assert_eq!(BandwidthProfileManager::new(false, 1500u32, 1500u32).max_profile().short_edge, 0u32);
        assert_eq!(BandwidthProfileManager::new(true, 1500u32, 1500u32).max_profile().short_edge, 0u32);

        let tiny = VideoProbe {
            codec_name: "h264".into(),
            profile: "Baseline".into(),
            has_b_frames: 0,
            width: 64,
            height: 36,
            fps: Some(20.0),
            bit_rate_kbps: Some(50),
            pix_fmt: Some("yuv420p".into()),
        };
        assert!(!probe_has_usable_size(&tiny));
        assert!(!can_passthrough(&tiny, p720));
        assert_eq!(effective_transcode_size(p720, Some(&tiny)), (1280u32, 720u32));
    }

    #[test]
    fn low_rung_never_encodes_720p_and_preserves_bpp_floor() {
        for &rung in &HW_BANDWIDTH_PROFILES {
            let (w, h) = encoder_size_for_rung(1280u32, 720u32, rung, rung.bitrate_kbps);
            let enc = initial_encoder_profile((1280u32, 720u32), rung, 900u32);
            assert_eq!(enc.fps, encoder_fps_for_rung(rung));
            let hdr = y4m_header_with_fps(b"YUV4MPEG2 W1280 H720 F24:1 Ip A0:0 C420mpeg2\n", enc.fps);
            let hdr_str = std::str::from_utf8(&hdr).unwrap();
            let f_tok = hdr_str
                .split_whitespace()
                .find(|t| t.starts_with('F'))
                .expect("Y4M header must contain F tag");
            let (num_s, den_s) = f_tok[1..].split_once(':').expect("Y4M F tag must be num:den");
            let num: u32 = num_s.parse().unwrap();
            let den: u32 = den_s.parse().unwrap();
            assert_eq!((num, den), (rung.fps.clamp(1u32, 60u32), 1u32));
            let header_fps = f64::from(num) / f64::from(den);
            if rung.bitrate_kbps < MIN_HD_BITRATE_KBPS {
                let short = w.min(h);
                assert!(short <= rung.short_edge && short < 720u32, "rung {} gave {w}x{h}", rung.id);
                assert_eq!((enc.width, enc.height), (w, h));
                if (200u32..=600u32).contains(&rung.bitrate_kbps) {
                    let bpp = (f64::from(enc.bitrate) * 1000.0)
                        / (f64::from(enc.width) * f64::from(enc.height) * header_fps);
                    assert!(bpp >= 0.08, "rung {} bpp={bpp:.4} too low at {}x{}@{}fps", rung.id, enc.width, enc.height, header_fps);
                }
            }
        }
        assert_eq!(
            y4m_header_with_fps(b"YUV4MPEG2 W1280 H720 Ip\n", 15u32),
            b"YUV4MPEG2 W1280 H720 Ip F15:1\n"
        );
        assert_eq!(
            y4m_header_with_fps(b"YUV4MPEG2 W1280 H720 F30000:1001 Ip\n", 15u32),
            b"YUV4MPEG2 W1280 H720 F15:1 Ip\n"
        );
        assert_eq!(MIN_540P_BITRATE_KBPS, 800u32);
        assert_eq!(MIN_HD_BITRATE_KBPS, 1200u32);
        assert_eq!(
            encoder_size_for_rung(1280u32, 720u32, HW_BANDWIDTH_PROFILES[9], HW_BANDWIDTH_PROFILES[9].bitrate_kbps),
            (960u32, 540u32)
        );
        assert_eq!(
            encoder_size_for_rung(1280u32, 720u32, HW_BANDWIDTH_PROFILES[12], HW_BANDWIDTH_PROFILES[12].bitrate_kbps),
            (1280u32, 720u32)
        );
        let fallback_900 = BandwidthProfile { id: 100, bitrate_kbps: 900, fps: 24, short_edge: 0, audio_kbps: 64 };
        assert_eq!(encoder_size_for_rung(1280u32, 720u32, fallback_900, 900u32), (960u32, 540u32));
        let fallback_400 = BandwidthProfile { id: 99, bitrate_kbps: 400, fps: 15, short_edge: 0, audio_kbps: 64 };
        assert_eq!(encoder_size_for_rung(1280u32, 720u32, fallback_400, 400u32), (640u32, 360u32));
        let fallback_150 = BandwidthProfile { id: 98, bitrate_kbps: 150, fps: 10, short_edge: 0, audio_kbps: 32 };
        assert_eq!(encoder_size_for_rung(1280u32, 720u32, fallback_150, 150u32), (426u32, 240u32));
    }

    #[test]
    fn encoded_sps_info_parses_size_and_vui_fps() {
        struct BitWriter {
            buf: Vec<u8>,
            cur: u8,
            bits: u8,
        }
        impl BitWriter {
            fn new() -> Self {
                Self { buf: Vec::new(), cur: 0u8, bits: 0u8 }
            }
            fn bit(&mut self, b: u32) {
                self.cur = (self.cur << 1) | ((b & 1u32) as u8);
                self.bits += 1u8;
                if self.bits == 8u8 {
                    self.buf.push(self.cur);
                    self.cur = 0u8;
                    self.bits = 0u8;
                }
            }
            fn bits(&mut self, val: u32, count: usize) {
                for i in (0usize..count).rev() {
                    self.bit((val >> i) & 1u32);
                }
            }
            fn ue(&mut self, val: u32) {
                let code: u32 = val + 1u32;
                let n: usize = (32u32 - code.leading_zeros()) as usize;
                for _ in 0usize..(n - 1usize) {
                    self.bit(0u32);
                }
                self.bits(code, n);
            }
            fn finish_rbsp(mut self) -> Vec<u8> {
                self.bit(1u32);
                if self.bits > 0u8 {
                    self.buf.push(self.cur << (8u8 - self.bits));
                }
                self.buf
            }
        }
        fn make_sps_nal(vui_timing: Option<(u32, u32)>) -> Vec<u8> {
            let mut w = BitWriter::new();
            w.bits(66u32, 8usize);
            w.bits(0x801Fu32, 16usize);
            w.ue(0u32);
            w.ue(0u32);
            w.ue(0u32);
            w.ue(0u32);
            w.ue(1u32);
            w.bit(0u32);
            w.ue(39u32);
            w.ue(22u32);
            w.bit(1u32);
            w.bit(1u32);
            w.bit(1u32);
            w.ue(0u32);
            w.ue(0u32);
            w.ue(0u32);
            w.ue(4u32);
            match vui_timing {
                None => w.bit(0u32),
                Some((num_units, time_scale)) => {
                    w.bit(1u32);
                    w.bit(0u32);
                    w.bit(0u32);
                    w.bit(0u32);
                    w.bit(0u32);
                    w.bit(1u32);
                    w.bits(num_units, 32usize);
                    w.bits(time_scale, 32usize);
                    w.bit(1u32);
                }
            }
            let rbsp = w.finish_rbsp();
            let mut nal = vec![0x00u8, 0x00u8, 0x00u8, 0x01u8, 0x67u8];
            let mut zeros = 0u8;
            for b in rbsp {
                if zeros >= 2u8 && b <= 3u8 {
                    nal.push(3u8);
                    zeros = 0u8;
                }
                nal.push(b);
                zeros = if b == 0u8 { zeros + 1u8 } else { 0u8 };
            }
            nal
        }

        let sps_15 = make_sps_nal(Some((1u32, 30u32)));
        let (w15, h15, fps15) = encoded_sps_info(&sps_15).expect("15fps SPS");
        assert_eq!((w15, h15), (640u32, 360u32));
        assert!((fps15.expect("VUI fps15") - 15.0).abs() < 1e-6);

        let sps_24 = make_sps_nal(Some((1u32, 48u32)));
        let (w24, h24, fps24) = encoded_sps_info(&sps_24).expect("24fps SPS");
        assert_eq!((w24, h24), (640u32, 360u32));
        assert!((fps24.expect("VUI fps24") - 24.0).abs() < 1e-6);

        let sps_no_vui = make_sps_nal(None);
        assert_eq!(encoded_sps_info(&sps_no_vui), Some((640u32, 360u32, None)));
        assert_eq!(encoded_size(&sps_no_vui), Some((640u32, 360u32)));
    }

    #[test]
    fn persistent_encoder_args_for_input_scales_only_when_shrinking() {
        let low = Profile { width: 640, height: 360, fps: 15, bitrate: 300 };
        let scaled = persistent_encoder_args_for_input(low, Some((1280u32, 720u32)), VideoEncoder::Libx264);
        assert!(scaled.windows(2).any(|w| w == ["-sws_flags", "fast_bilinear"]));
        assert!(scaled.windows(2).any(|w| w == ["-vf", "scale=640:360"]));

        let full = Profile { width: 1280, height: 720, fps: 30, bitrate: 900 };
        let unscaled = persistent_encoder_args_for_input(full, Some((1280u32, 720u32)), VideoEncoder::Libx264);
        assert!(!unscaled.iter().any(|arg| arg == "-vf"));
    }

    #[test]
    fn bandwidth_profile_manager_same_tier_5s_and_res_upgrade_20s_climb() {
        let t0 = Instant::now();
        let mut mgr = BandwidthProfileManager::new(true, 300u32, 900u32);
        assert_eq!(mgr.current().id, 4u8);
        for step in 0..=28u64 {
            let _ = mgr.estimate(900u32, t0 + Duration::from_millis(step * 250u64));
        }
        // At 7s: only one 5s same-tier step (300 -> 400).
        assert_eq!(mgr.current().id, 5u8);
        for step in 29..=62u64 {
            let _ = mgr.estimate(900u32, t0 + Duration::from_millis(step * 250u64));
        }
        // At 15.5s: climbed within tier 1 up to 700 kbps (rung 8).
        assert_eq!(mgr.current().id, 8u8);
        for step in 63..=142u64 {
            let _ = mgr.estimate(900u32, t0 + Duration::from_millis(step * 250u64));
        }
        // At 35.5s (19.75s since entering hold at 15.75s): still tier 1 (rung 8).
        assert_eq!(mgr.current().id, 8u8);
        let _ = mgr.estimate(900u32, t0 + Duration::from_millis(143u64 * 250u64));
        // At 35.75s (20s hold satisfied): climbs into tier 2 (900 kbps, rung 10).
        assert_eq!(mgr.current().id, 10u8);
    }

    #[test]
    fn initial_encoder_profile_and_restart_match_low_and_high_bwe() {
        let dims = (1280u32, 720u32);
        let rung10 = HW_BANDWIDTH_PROFILES[9];
        let clean = initial_encoder_profile(dims, rung10, 900u32);
        assert_eq!(clean, Profile { width: 960, height: 540, fps: 30, bitrate: 900 });
        assert_eq!(classify_encoder_mismatch(rung10, clean, dims, 900u32), None);

        // Config ceiling 1500 kbps with initial BWE rung 900 must start at 900 kbps, not 1500.
        let capped = initial_encoder_profile(dims, rung10, 1500u32);
        assert_eq!(capped, Profile { width: 960, height: 540, fps: 30, bitrate: 900 });
        assert_eq!(classify_encoder_mismatch(rung10, capped, dims, 1500u32), None);

        // SW rung 9 (800 kbps) with config ceiling 1500 must start at 800 kbps / 540p (not upscaling 360p).
        let sw_9 = SW_BANDWIDTH_PROFILES[8];
        let sw_dims = (640u32, 360u32);
        let sw_capped = initial_encoder_profile(sw_dims, sw_9, 1500u32);
        assert_eq!(sw_capped, Profile { width: 640, height: 360, fps: 24, bitrate: 800 });
        let sw_540_capped = initial_encoder_profile(dims, sw_9, 1500u32);
        assert_eq!(sw_540_capped, Profile { width: 960, height: 540, fps: 24, bitrate: 800 });

        // Config ceiling 900 clamps higher BWE rung (1500 kbps) down to 900 kbps / 540p.
        let rung16 = HW_BANDWIDTH_PROFILES[15];
        let clamped_900 = initial_encoder_profile(dims, rung16, 900u32);
        assert_eq!(clamped_900.bitrate, 900u32);
        assert_eq!((clamped_900.width, clamped_900.height), (960u32, 540u32));

        let rung4 = HW_BANDWIDTH_PROFILES[3];
        let degraded = initial_encoder_profile(dims, rung4, 900u32);
        assert_eq!(degraded, Profile { width: 640, height: 360, fps: 15, bitrate: 300 });
        assert_eq!(classify_encoder_mismatch(rung4, degraded, dims, 900u32), None);

        let rung6 = HW_BANDWIDTH_PROFILES[5];
        assert_eq!(
            classify_encoder_mismatch(rung6, clean, dims, 900u32),
            Some(EncoderMismatch::Urgent(Profile { width: 640, height: 360, fps: 20, bitrate: 500 }))
        );

        // Same-resolution bitrate/fps changes below 2x must NOT trigger encoder restarts.
        let enc_500_360 = Profile { width: 640, height: 360, fps: 20, bitrate: 500 };
        let rung8 = HW_BANDWIDTH_PROFILES[7];
        assert_eq!(classify_encoder_mismatch(rung8, enc_500_360, dims, 900u32), None);
        assert_eq!(classify_encoder_mismatch(rung6, degraded, dims, 900u32), None);

        let enc_1500_720 = Profile { width: 1280, height: 720, fps: 30, bitrate: 1500 };
        let rung19 = HW_BANDWIDTH_PROFILES[18];
        assert_eq!(classify_encoder_mismatch(rung19, enc_1500_720, dims, 2500u32), None);

        // 2x increase within the same tier still triggers Urgent restart.
        let rung7 = HW_BANDWIDTH_PROFILES[6];
        assert_eq!(
            classify_encoder_mismatch(rung7, degraded, dims, 900u32),
            Some(EncoderMismatch::Urgent(Profile { width: 640, height: 360, fps: 24, bitrate: 600 }))
        );

        // Resolution changes always trigger Urgent restart.
        let enc_700_360 = Profile { width: 640, height: 360, fps: 24, bitrate: 700 };
        assert_eq!(
            classify_encoder_mismatch(rung10, enc_700_360, dims, 900u32),
            Some(EncoderMismatch::Urgent(Profile { width: 960, height: 540, fps: 30, bitrate: 900 }))
        );

        let rung13 = HW_BANDWIDTH_PROFILES[12];
        assert_eq!(
            classify_encoder_mismatch(rung13, clean, dims, 1500u32),
            Some(EncoderMismatch::Urgent(Profile { width: 1280, height: 720, fps: 30, bitrate: 1200 }))
        );
    }

    #[test]
    fn encoder_converges_from_700_to_900_and_300_to_900_on_recovery() {
        let dims = (1280u32, 720u32);
        let t0 = Instant::now();

        // 1. Steady 360p/700 kbps recovers to 540p/900 kbps (20s res-upgrade hold + 1s Urgent hold = 21000ms).
        let mut mgr_700 = BandwidthProfileManager::new(true, 700u32, 900u32);
        let mut enc_700 = initial_encoder_profile(dims, mgr_700.current(), 900u32);
        assert_eq!(enc_700, Profile { width: 640, height: 360, fps: 24, bitrate: 700 });
        let mut tracker_700 = EncoderRestartTracker::default();
        let mut restarts_700 = 0u32;
        let mut enc_700_reached_900_ms: Option<u64> = None;
        for step in 0..=96u64 {
            let elapsed_ms: u64 = step * 250u64;
            let now = t0 + Duration::from_millis(elapsed_ms);
            let _ = mgr_700.estimate(900u32, now);
            let target = ActiveEncoderTarget { rung: mgr_700.current(), suspended: false };
            if let Some(next) = tracker_700.poll(target, enc_700, dims, 900u32, now) {
                enc_700 = next;
                restarts_700 += 1u32;
                if enc_700.bitrate >= 900u32 && enc_700_reached_900_ms.is_none() {
                    enc_700_reached_900_ms = Some(elapsed_ms);
                }
            }
        }
        assert_eq!(mgr_700.current().id, 10u8);
        assert_eq!(enc_700, Profile { width: 960, height: 540, fps: 30, bitrate: 900 });
        assert_eq!(restarts_700, 1u32);
        assert_eq!(enc_700_reached_900_ms, Some(21000u64));

        // 2. Recovery from 300 kbps -> 900 kbps: 1 urgent 2x restart at 600 kbps + 1 res-change restart at 900 kbps.
        let mut mgr_300 = BandwidthProfileManager::new(true, 300u32, 900u32);
        let mut enc_300 = initial_encoder_profile(dims, mgr_300.current(), 900u32);
        assert_eq!(enc_300, Profile { width: 640, height: 360, fps: 15, bitrate: 300 });
        let mut tracker_300 = EncoderRestartTracker::default();
        let mut restarts_300 = 0u32;
        let mut bwe_300_reached_900_ms: Option<u64> = None;
        let mut enc_300_reached_900_ms: Option<u64> = None;
        for step in 0..=160u64 {
            let elapsed_ms: u64 = step * 250u64;
            let now = t0 + Duration::from_millis(elapsed_ms);
            let _ = mgr_300.estimate(900u32, now);
            if mgr_300.current().bitrate_kbps >= 900u32 && bwe_300_reached_900_ms.is_none() {
                bwe_300_reached_900_ms = Some(elapsed_ms);
            }
            let target = ActiveEncoderTarget { rung: mgr_300.current(), suspended: false };
            if let Some(next) = tracker_300.poll(target, enc_300, dims, 900u32, now) {
                enc_300 = next;
                restarts_300 += 1u32;
                if enc_300.bitrate >= 900u32 && enc_300_reached_900_ms.is_none() {
                    enc_300_reached_900_ms = Some(elapsed_ms);
                }
            }
        }
        assert_eq!(mgr_300.current().id, 10u8);
        assert_eq!(enc_300, Profile { width: 960, height: 540, fps: 30, bitrate: 900 });
        assert_eq!(restarts_300, 2u32);
        assert_eq!(bwe_300_reached_900_ms, Some(35750u64));
        assert_eq!(enc_300_reached_900_ms, Some(36750u64));

        // 3. Transient <1s bump does not trigger an unnecessary urgent restart.
        let mut tracker_blip = EncoderRestartTracker::default();
        let rung10 = ActiveEncoderTarget { rung: HW_BANDWIDTH_PROFILES[9], suspended: false };
        let rung8 = ActiveEncoderTarget { rung: HW_BANDWIDTH_PROFILES[7], suspended: false };
        let base_700 = Profile { width: 640, height: 360, fps: 24, bitrate: 700 };
        assert_eq!(tracker_blip.poll(rung10, base_700, dims, 900u32, t0), None);
        assert_eq!(tracker_blip.poll(rung10, base_700, dims, 900u32, t0 + Duration::from_millis(500)), None);
        assert_eq!(tracker_blip.poll(rung8, base_700, dims, 900u32, t0 + Duration::from_millis(900)), None);
        assert!(!tracker_blip.is_pending());
    }

    #[test]
    fn feed_pacing_fps_tracks_active_encoder_profile_until_restart() {
        let dims = (1280u32, 720u32);
        let t0 = Instant::now();
        let rung4 = HW_BANDWIDTH_PROFILES[3];
        let rung6 = HW_BANDWIDTH_PROFILES[5];
        let rung10 = HW_BANDWIDTH_PROFILES[9];
        let mut enc = initial_encoder_profile(dims, rung4, 900u32);
        assert_eq!(enc, Profile { width: 640, height: 360, fps: 15, bitrate: 300 });
        assert_eq!(feed_pacing_fps(enc), 15u32);
        assert_eq!(
            y4m_header_with_fps(b"YUV4MPEG2 W1280 H720 F24:1 Ip\n", enc.fps),
            b"YUV4MPEG2 W1280 H720 F15:1 Ip\n"
        );

        // Same-resolution 300 -> 500 never restarts ffmpeg; pacing stays synced at 15fps.
        let target_500 = ActiveEncoderTarget { rung: rung6, suspended: false };
        let mut tracker = EncoderRestartTracker::default();
        assert_eq!(tracker.poll(target_500, enc, dims, 900u32, t0), None);
        assert_eq!(tracker.poll(target_500, enc, dims, 900u32, t0 + Duration::from_secs(5)), None);
        assert_eq!(feed_pacing_fps(enc), 15u32);

        // Resolution change 300 (360p) -> 900 (540p) restarts after 1s urgent hold.
        let target_900 = ActiveEncoderTarget { rung: rung10, suspended: false };
        assert_eq!(tracker.poll(target_900, enc, dims, 900u32, t0 + Duration::from_secs(6)), None);
        assert_eq!(tracker.poll(target_900, enc, dims, 900u32, t0 + Duration::from_millis(6500)), None);
        assert_eq!(feed_pacing_fps(enc), 15u32);

        let next = tracker
            .poll(target_900, enc, dims, 900u32, t0 + Duration::from_secs(7))
            .expect("360p->540p must restart encoder after 1s urgent hold");
        assert_eq!(next, Profile { width: 960, height: 540, fps: 30, bitrate: 900 });
        enc = next;
        assert_eq!(feed_pacing_fps(enc), 30u32);
        assert_eq!(
            y4m_header_with_fps(b"YUV4MPEG2 W1280 H720 F24:1 Ip\n", enc.fps),
            b"YUV4MPEG2 W1280 H720 F30:1 Ip\n"
        );
    }

    fn synthetic_mjpeg_frame(width: u32, height: u32) -> Vec<u8> {
        let output = std::process::Command::new(ffmpeg_bin())
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                &format!("testsrc2=size={width}x{height}:rate=15"),
                "-frames:v",
                "1",
                "-threads",
                "1",
                "-q:v",
                "8",
                "-f",
                "mjpeg",
                "pipe:1",
            ])
            .output()
            .expect("FFmpeg required");
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert!(output.stdout.len() >= 4 && output.stdout[..2] == [0xFF, 0xD8] && output.stdout[output.stdout.len() - 2..] == [0xFF, 0xD9]);
        output.stdout
    }

    #[tokio::test]
    async fn browser_source_placeholder_64x36_then_640x480_and_1280x720_keeps_fixed_canvas() {
        let profile = Profile { width: 1280, height: 720, fps: 24, bitrate: 900 };
        let encoder = detect_video_encoder_cached(&ffmpeg_bin(), cfg!(target_os = "macos")).unwrap();
        let hw = matches!(encoder, VideoEncoder::H264VideoToolbox);
        let max_edge = BandwidthProfileManager::new(hw, 800u32, profile.bitrate).max_profile().short_edge;
        let expected_profile = fixed_canvas_profile(profile, (max_edge > 0u32).then_some(max_edge));
        let expected_canvas = (expected_profile.width, expected_profile.height);
        assert_ne!(expected_canvas, (64u32, 36u32));

        let feed = super::super::browser_cam::BrowserFeed::new();
        feed.push(&synthetic_mjpeg_frame(64u32, 36u32)).unwrap();

        let (tx, mut rx) = tokio_mpsc::channel(64);
        let feedback = Arc::new(Mutex::new(Feedback::default()));
        let source_info = Arc::new(Mutex::new(None));
        let key_req = Arc::new(KeyRequest::new());
        let (_bwe_tx, bwe_rx) = watch::channel(BandwidthTarget { target_kbps: 800u32, suspended: false });
        let encoder_metrics = Arc::new(Mutex::new(EncoderMetrics::default()));
        let task = tokio::spawn(source_with_bwe(
            Source::Browser(feed.clone()),
            profile,
            1u64,
            false,
            tx,
            feedback,
            source_info.clone(),
            key_req.clone(),
            Some(bwe_rx),
            encoder_metrics.clone(),
        ));

        let first = tokio::time::timeout(Duration::from_secs(8), async {
            while let Some(frame) = rx.recv().await {
                if frame.key {
                    return frame;
                }
            }
            panic!("video source closed before first keyframe");
        })
        .await
        .expect("timed out waiting for first keyframe");
        assert_eq!(encoded_size(&first.bytes), Some(expected_canvas));
        let info1 = source_info.lock().unwrap_or_else(|e| e.into_inner()).expect("source_info must exist");
        assert_eq!((info1.1.width, info1.1.height), expected_canvas);

        // Push 640x480 real camera frame -> must stay on fixed canvas, never 64x36.
        feed.push(&synthetic_mjpeg_frame(640u32, 480u32)).unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        while rx.try_recv().is_ok() {}
        key_req.request();
        let after_640 = tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(frame) = rx.recv().await {
                if frame.key {
                    return frame;
                }
            }
            panic!("video source closed after 640x480 frame");
        })
        .await
        .expect("timed out waiting for keyframe after 640x480");
        assert_eq!(encoded_size(&after_640.bytes), Some(expected_canvas));
        let info2 = source_info.lock().unwrap_or_else(|e| e.into_inner()).expect("source_info must exist");
        assert_eq!((info2.1.width, info2.1.height), expected_canvas);

        // Mid-stream switch 640x480 -> 1280x720 must not stall or restart persistent encoder.
        feed.push(&synthetic_mjpeg_frame(1280u32, 720u32)).unwrap();
        tokio::time::sleep(Duration::from_millis(350)).await;
        while rx.try_recv().is_ok() {}
        let active_frame = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("timed out waiting for frame after 1280x720 switch")
            .expect("video source closed after 1280x720 switch");
        assert!(!active_frame.bytes.is_empty());
        key_req.request();
        let after_720 = tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(frame) = rx.recv().await {
                if frame.key {
                    return frame;
                }
            }
            panic!("video source closed after 1280x720 key_req");
        })
        .await
        .expect("timed out waiting for keyframe after 1280x720");
        assert_eq!(encoded_size(&after_720.bytes), Some(expected_canvas));

        let metrics = *encoder_metrics.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(metrics.encoder_spawns, 1u32);
        assert_eq!(metrics.encoder_restarts, 0u32);

        task.abort();
        let _ = task.await;
    }

    #[tokio::test]
    async fn browser_source_640x360_keeps_native_sps_without_upscaling_to_720p() {
        let profile = Profile { width: 1280, height: 720, fps: 24, bitrate: 2500 };
        let feed = super::super::browser_cam::BrowserFeed::new();
        feed.push(&synthetic_mjpeg_frame(640u32, 360u32)).unwrap();

        let (tx, mut rx) = tokio_mpsc::channel(64);
        let feedback = Arc::new(Mutex::new(Feedback::default()));
        let source_info = Arc::new(Mutex::new(None));
        let key_req = Arc::new(KeyRequest::new());
        let (_bwe_tx, bwe_rx) = watch::channel(BandwidthTarget { target_kbps: 2500u32, suspended: false });
        let encoder_metrics = Arc::new(Mutex::new(EncoderMetrics::default()));
        let task = tokio::spawn(source_with_bwe(
            Source::Browser(feed.clone()),
            profile,
            1u64,
            false,
            tx,
            feedback,
            source_info.clone(),
            key_req,
            Some(bwe_rx),
            encoder_metrics,
        ));

        let first = tokio::time::timeout(Duration::from_secs(8), async {
            while let Some(frame) = rx.recv().await {
                if frame.key {
                    return frame;
                }
            }
            panic!("video source closed before first keyframe");
        })
        .await
        .expect("timed out waiting for first keyframe");
        assert_eq!(encoded_size(&first.bytes), Some((640u32, 360u32)));
        let info1 = source_info.lock().unwrap_or_else(|e| e.into_inner()).expect("source_info must exist");
        assert_eq!((info1.1.width, info1.1.height), (640u32, 360u32));

        task.abort();
        let _ = task.await;
    }

    #[tokio::test]
    async fn browser_source_late_640x360_keeps_native_sps_without_upscaling_to_720p() {
        let profile = Profile { width: 1280, height: 720, fps: 24, bitrate: 2500 };
        let feed = super::super::browser_cam::BrowserFeed::new();

        let (tx, mut rx) = tokio_mpsc::channel(64);
        let feedback = Arc::new(Mutex::new(Feedback::default()));
        let source_info = Arc::new(Mutex::new(None));
        let key_req = Arc::new(KeyRequest::new());
        let (_bwe_tx, bwe_rx) = watch::channel(BandwidthTarget { target_kbps: 2500u32, suspended: false });
        let encoder_metrics = Arc::new(Mutex::new(EncoderMetrics::default()));
        let started = Instant::now();
        let task = tokio::spawn(source_with_bwe(
            Source::Browser(feed.clone()),
            profile,
            1u64,
            false,
            tx,
            feedback,
            source_info.clone(),
            key_req,
            Some(bwe_rx),
            encoder_metrics,
        ));

        let fallback_key = tokio::time::timeout(Duration::from_secs(8), async {
            while let Some(frame) = rx.recv().await {
                if frame.key {
                    return frame;
                }
            }
            panic!("video source closed before fallback keyframe");
        })
        .await
        .expect("timed out waiting for fallback keyframe");
        assert!(started.elapsed() >= Duration::from_millis(1400));
        assert_eq!(encoded_size(&fallback_key.bytes), Some((1280u32, 720u32)));

        feed.push(&synthetic_mjpeg_frame(640u32, 360u32)).unwrap();
        let native_key = tokio::time::timeout(Duration::from_secs(8), async {
            while let Some(frame) = rx.recv().await {
                if frame.key && encoded_size(&frame.bytes) == Some((640u32, 360u32)) {
                    return frame;
                }
            }
            panic!("video source closed before native 640x360 keyframe");
        })
        .await
        .expect("timed out waiting for native 640x360 keyframe after late push");
        assert_eq!(encoded_size(&native_key.bytes), Some((640u32, 360u32)));
        let info = source_info.lock().unwrap_or_else(|e| e.into_inner()).expect("source_info must exist");
        assert_eq!((info.1.width, info.1.height), (640u32, 360u32));

        task.abort();
        let _ = task.await;
    }

    #[tokio::test]
    async fn browser_source_late_192x108_keeps_native_sps_without_upscaling_to_720p() {
        let profile = Profile { width: 1280, height: 720, fps: 24, bitrate: 2500 };
        let feed = super::super::browser_cam::BrowserFeed::new();

        let (tx, mut rx) = tokio_mpsc::channel(64);
        let feedback = Arc::new(Mutex::new(Feedback::default()));
        let source_info = Arc::new(Mutex::new(None));
        let key_req = Arc::new(KeyRequest::new());
        let (_bwe_tx, bwe_rx) = watch::channel(BandwidthTarget { target_kbps: 2500u32, suspended: false });
        let encoder_metrics = Arc::new(Mutex::new(EncoderMetrics::default()));
        let started = Instant::now();
        let task = tokio::spawn(source_with_bwe(
            Source::Browser(feed.clone()),
            profile,
            1u64,
            false,
            tx,
            feedback,
            source_info.clone(),
            key_req,
            Some(bwe_rx),
            encoder_metrics,
        ));

        let fallback_key = tokio::time::timeout(Duration::from_secs(8), async {
            while let Some(frame) = rx.recv().await {
                if frame.key {
                    return frame;
                }
            }
            panic!("video source closed before fallback keyframe");
        })
        .await
        .expect("timed out waiting for fallback keyframe");
        assert!(started.elapsed() >= Duration::from_millis(1400));
        assert_eq!(encoded_size(&fallback_key.bytes), Some((1280u32, 720u32)));

        feed.push(&synthetic_mjpeg_frame(192u32, 108u32)).unwrap();
        let native_key = tokio::time::timeout(Duration::from_secs(8), async {
            while let Some(frame) = rx.recv().await {
                if frame.key && encoded_size(&frame.bytes) == Some((192u32, 108u32)) {
                    return frame;
                }
            }
            panic!("video source closed before native 192x108 keyframe");
        })
        .await
        .expect("timed out waiting for native 192x108 keyframe after late push");
        assert_eq!(encoded_size(&native_key.bytes), Some((192u32, 108u32)));
        let info = source_info.lock().unwrap_or_else(|e| e.into_inner()).expect("source_info must exist");
        assert_eq!((info.1.width, info.1.height), (192u32, 108u32));

        task.abort();
        let _ = task.await;
    }

    #[tokio::test]
    async fn browser_source_unreadable_late_frame_then_640x360_keeps_native_sps() {
        let profile = Profile { width: 1280, height: 720, fps: 24, bitrate: 2500 };
        let feed = super::super::browser_cam::BrowserFeed::new();

        let (tx, mut rx) = tokio_mpsc::channel(64);
        let feedback = Arc::new(Mutex::new(Feedback::default()));
        let source_info = Arc::new(Mutex::new(None));
        let key_req = Arc::new(KeyRequest::new());
        let (_bwe_tx, bwe_rx) = watch::channel(BandwidthTarget { target_kbps: 2500u32, suspended: false });
        let encoder_metrics = Arc::new(Mutex::new(EncoderMetrics::default()));
        let started = Instant::now();
        let task = tokio::spawn(source_with_bwe(
            Source::Browser(feed.clone()),
            profile,
            1u64,
            false,
            tx,
            feedback,
            source_info.clone(),
            key_req,
            Some(bwe_rx),
            encoder_metrics,
        ));

        let fallback_key = tokio::time::timeout(Duration::from_secs(8), async {
            while let Some(frame) = rx.recv().await {
                if frame.key {
                    return frame;
                }
            }
            panic!("video source closed before fallback keyframe");
        })
        .await
        .expect("timed out waiting for fallback keyframe");
        assert!(started.elapsed() >= Duration::from_millis(1400));
        assert_eq!(encoded_size(&fallback_key.bytes), Some((1280u32, 720u32)));

        let unreadable_jpeg = [0xFFu8, 0xD8, 0xFF, 0xDA, 0x00, 0x04, 0x00, 0x00, 0xFF, 0xD9];
        feed.push(&unreadable_jpeg).unwrap();
        tokio::time::sleep(Duration::from_millis(80)).await;
        feed.push(&synthetic_mjpeg_frame(640u32, 360u32)).unwrap();

        let native_key = tokio::time::timeout(Duration::from_secs(8), async {
            while let Some(frame) = rx.recv().await {
                if frame.key && encoded_size(&frame.bytes) == Some((640u32, 360u32)) {
                    return frame;
                }
            }
            panic!("video source closed before native 640x360 keyframe");
        })
        .await
        .expect("timed out waiting for native 640x360 keyframe after late push");
        assert_eq!(encoded_size(&native_key.bytes), Some((640u32, 360u32)));
        let info = source_info.lock().unwrap_or_else(|e| e.into_inner()).expect("source_info must exist");
        assert_eq!((info.1.width, info.1.height), (640u32, 360u32));

        task.abort();
        let _ = task.await;
    }

    #[tokio::test]
    async fn http_mjpeg_single_get_source_probes_and_encodes_without_upscaling_to_720p() {
        let frame_640x360 = Arc::new(synthetic_mjpeg_frame(640u32, 360u32));
        let requests = Arc::new(AtomicU64::new(0u64));
        let requests_srv = Arc::clone(&requests);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = reqwest::Url::parse(&format!("http://{}/mjpeg-once", listener.local_addr().unwrap())).unwrap();
        let _server = AbortOnDrop(tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else { break; };
                let jpeg = Arc::clone(&frame_640x360);
                let count = requests_srv.fetch_add(1u64, Ordering::SeqCst) + 1u64;
                tokio::spawn(async move {
                    let mut req_buf = [0u8; 1024];
                    let _ = socket.read(&mut req_buf).await;
                    if count > 1u64 {
                        let _ = socket
                            .write_all(b"HTTP/1.1 410 Gone\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                        return;
                    }
                    if socket
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=frame\r\nConnection: close\r\n\r\n")
                        .await
                        .is_err()
                    {
                        return;
                    }
                    loop {
                        let header = format!(
                            "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                            jpeg.len()
                        );
                        if socket.write_all(header.as_bytes()).await.is_err()
                            || socket.write_all(&jpeg).await.is_err()
                            || socket.write_all(b"\r\n").await.is_err()
                        {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                });
            }
        }));

        let profile = Profile { width: 1280, height: 720, fps: 24, bitrate: 2500 };
        let (tx, mut rx) = tokio_mpsc::channel(64);
        let feedback = Arc::new(Mutex::new(Feedback::default()));
        let source_info = Arc::new(Mutex::new(None));
        let key_req = Arc::new(KeyRequest::new());
        let (_bwe_tx, bwe_rx) = watch::channel(BandwidthTarget { target_kbps: 2500u32, suspended: false });
        let encoder_metrics = Arc::new(Mutex::new(EncoderMetrics::default()));
        let task = tokio::spawn(source_with_bwe(
            Source::Network(url),
            profile,
            1u64,
            true,
            tx,
            feedback,
            source_info.clone(),
            key_req,
            Some(bwe_rx),
            encoder_metrics,
        ));

        let first = tokio::time::timeout(Duration::from_secs(8), async {
            while let Some(frame) = rx.recv().await {
                if frame.key {
                    return frame;
                }
            }
            panic!("http mjpeg single-GET source closed before first keyframe");
        })
        .await
        .expect("timed out waiting for first single-GET keyframe");
        assert_eq!(requests.load(Ordering::SeqCst), 1u64);
        assert_eq!(encoded_size(&first.bytes), Some((640u32, 360u32)));
        let info = source_info.lock().unwrap_or_else(|e| e.into_inner()).expect("source_info must exist");
        assert_eq!((info.1.width, info.1.height), (640u32, 360u32));

        task.abort();
        let _ = task.await;
    }

    #[tokio::test]
    async fn http_mjpeg_delayed_body_single_get_keeps_native_sps_without_upscaling_to_720p() {
        let frame_640x360 = Arc::new(synthetic_mjpeg_frame(640u32, 360u32));
        let requests = Arc::new(AtomicU64::new(0u64));
        let requests_srv = Arc::clone(&requests);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = reqwest::Url::parse(&format!("http://{}/mjpeg-delayed", listener.local_addr().unwrap())).unwrap();
        let _server = AbortOnDrop(tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else { break; };
                let jpeg = Arc::clone(&frame_640x360);
                let count = requests_srv.fetch_add(1u64, Ordering::SeqCst) + 1u64;
                tokio::spawn(async move {
                    let mut req_buf = [0u8; 1024];
                    let _ = socket.read(&mut req_buf).await;
                    if count > 1u64 {
                        let _ = socket
                            .write_all(b"HTTP/1.1 410 Gone\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                        return;
                    }
                    if socket
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=frame\r\nConnection: close\r\n\r\n")
                        .await
                        .is_err()
                    {
                        return;
                    }
                    tokio::time::sleep(Duration::from_secs(6)).await;
                    loop {
                        let header = format!(
                            "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                            jpeg.len()
                        );
                        if socket.write_all(header.as_bytes()).await.is_err()
                            || socket.write_all(&jpeg).await.is_err()
                            || socket.write_all(b"\r\n").await.is_err()
                        {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                });
            }
        }));

        let profile = Profile { width: 1280, height: 720, fps: 24, bitrate: 2500 };
        let (tx, mut rx) = tokio_mpsc::channel(64);
        let feedback = Arc::new(Mutex::new(Feedback::default()));
        let source_info = Arc::new(Mutex::new(None));
        let key_req = Arc::new(KeyRequest::new());
        let (_bwe_tx, bwe_rx) = watch::channel(BandwidthTarget { target_kbps: 2500u32, suspended: false });
        let encoder_metrics = Arc::new(Mutex::new(EncoderMetrics::default()));
        let started = Instant::now();
        let task = tokio::spawn(source_with_bwe(
            Source::Network(url),
            profile,
            1u64,
            true,
            tx,
            feedback,
            source_info.clone(),
            key_req,
            Some(bwe_rx),
            encoder_metrics,
        ));

        let first = tokio::time::timeout(Duration::from_secs(16), async {
            while let Some(frame) = rx.recv().await {
                if frame.key {
                    return frame;
                }
            }
            panic!("http mjpeg delayed single-GET source closed before first keyframe");
        })
        .await
        .expect("timed out waiting for first delayed single-GET keyframe");
        assert!(started.elapsed() >= Duration::from_millis(5800));
        assert_eq!(requests.load(Ordering::SeqCst), 1u64);
        assert_eq!(encoded_size(&first.bytes), Some((640u32, 360u32)));
        let info = source_info.lock().unwrap_or_else(|e| e.into_inner()).expect("source_info must exist");
        assert_eq!((info.1.width, info.1.height), (640u32, 360u32));

        task.abort();
        let _ = task.await;
    }

    #[tokio::test]
    async fn http_mpegts_first_frame_after_1mib_single_get_keeps_native_sps() {
        let ts = std::process::Command::new(ffmpeg_bin())
            .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=15",
                   "-t", "4", "-c:v", "mpeg2video", "-g", "15", "-q:v", "4", "-f", "mpegts", "pipe:1"])
            .output()
            .expect("ffmpeg tạo MPEG-TS");
        assert!(ts.status.success() && !ts.stdout.is_empty());
        // 1,5 MiB gói TS rỗng (PID 0x1FFF) trước khung video đầu tiên
        let mut null_pkt = vec![0xFFu8; 188];
        null_pkt[..4].copy_from_slice(&[0x47, 0x1F, 0xFF, 0x10]);
        let mut body: Vec<u8> = Vec::with_capacity(1_700_000 + ts.stdout.len());
        while body.len() < 1_572_864 {
            body.extend_from_slice(&null_pkt);
        }
        body.extend_from_slice(&ts.stdout);
        let body = Arc::new(body);
        let requests = Arc::new(AtomicU64::new(0u64));
        let requests_srv = Arc::clone(&requests);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = reqwest::Url::parse(&format!("http://{}/live.ts", listener.local_addr().unwrap())).unwrap();
        let _server = AbortOnDrop(tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else { break; };
                let body = Arc::clone(&body);
                let count = requests_srv.fetch_add(1u64, Ordering::SeqCst) + 1u64;
                tokio::spawn(async move {
                    let mut req_buf = [0u8; 1024];
                    let _ = socket.read(&mut req_buf).await;
                    if count > 1u64 {
                        let _ = socket.write_all(b"HTTP/1.1 410 Gone\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                        return;
                    }
                    if socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: video/mp2t\r\nConnection: close\r\n\r\n").await.is_err() {
                        return;
                    }
                    for chunk in body.chunks(64 * 1024) {
                        if socket.write_all(chunk).await.is_err() {
                            return;
                        }
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    tokio::time::sleep(Duration::from_secs(30)).await;
                });
            }
        }));

        let profile = Profile { width: 1280, height: 720, fps: 24, bitrate: 2500 };
        let (tx, mut rx) = tokio_mpsc::channel(64);
        let feedback = Arc::new(Mutex::new(Feedback::default()));
        let source_info = Arc::new(Mutex::new(None));
        let key_req = Arc::new(KeyRequest::new());
        let (_bwe_tx, bwe_rx) = watch::channel(BandwidthTarget { target_kbps: 2500u32, suspended: false });
        let encoder_metrics = Arc::new(Mutex::new(EncoderMetrics::default()));
        let task = tokio::spawn(source_with_bwe(
            Source::Network(url), profile, 1u64, true, tx, feedback, source_info.clone(), key_req, Some(bwe_rx), encoder_metrics,
        ));
        let first = tokio::time::timeout(Duration::from_secs(20), async {
            while let Some(frame) = rx.recv().await {
                if frame.key {
                    return frame;
                }
            }
            panic!("MPEG-TS single-GET đóng trước keyframe đầu");
        })
        .await
        .expect("hết giờ chờ keyframe MPEG-TS");
        assert_eq!(requests.load(Ordering::SeqCst), 1u64);
        assert_eq!(encoded_size(&first.bytes), Some((640u32, 360u32)), "khung đầu sau 1 MiB vẫn phải giữ kích thước gốc");
        task.abort();
        let _ = task.await;
    }

    #[tokio::test]
    async fn http_mjpeg_source_resolution_change_keeps_fixed_canvas_and_reports_output_size() {
        let f64x36 = Arc::new(synthetic_mjpeg_frame(64u32, 36u32));
        let f640x480 = Arc::new(synthetic_mjpeg_frame(640u32, 480u32));
        let f1280x720 = Arc::new(synthetic_mjpeg_frame(1280u32, 720u32));
        let (frame_tx, frame_rx) = watch::channel(f64x36);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = reqwest::Url::parse(&format!("http://{}/mjpeg", listener.local_addr().unwrap())).unwrap();
        let _server = AbortOnDrop(tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else { break; };
                let rx = frame_rx.clone();
                tokio::spawn(async move {
                    if socket
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=frame\r\nConnection: close\r\n\r\n")
                        .await
                        .is_err()
                    {
                        return;
                    }
                    loop {
                        let jpeg = rx.borrow().clone();
                        let header = format!(
                            "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                            jpeg.len()
                        );
                        if socket.write_all(header.as_bytes()).await.is_err()
                            || socket.write_all(&jpeg).await.is_err()
                            || socket.write_all(b"\r\n").await.is_err()
                        {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                });
            }
        }));

        let profile = Profile { width: 640, height: 360, fps: 15, bitrate: 400 };
        let (tx, mut rx) = tokio_mpsc::channel(64);
        let feedback = Arc::new(Mutex::new(Feedback::default()));
        let source_info = Arc::new(Mutex::new(None));
        let key_req = Arc::new(KeyRequest::new());
        let (_bwe_tx, bwe_rx) = watch::channel(BandwidthTarget { target_kbps: 400u32, suspended: false });
        let encoder_metrics = Arc::new(Mutex::new(EncoderMetrics::default()));
        let task = tokio::spawn(source_with_bwe(
            Source::Network(url),
            profile,
            2u64,
            true,
            tx,
            feedback,
            source_info.clone(),
            key_req.clone(),
            Some(bwe_rx),
            encoder_metrics.clone(),
        ));

        let first = tokio::time::timeout(Duration::from_secs(8), async {
            while let Some(frame) = rx.recv().await {
                if frame.key {
                    return frame;
                }
            }
            panic!("http mjpeg source closed before first keyframe");
        })
        .await
        .expect("timed out waiting for first http mjpeg keyframe");
        assert_eq!(encoded_size(&first.bytes), Some((640u32, 360u32)));
        let info1 = source_info.lock().unwrap_or_else(|e| e.into_inner()).expect("source_info must exist");
        assert_eq!((info1.1.width, info1.1.height), (640u32, 360u32));

        let _ = frame_tx.send(f640x480);
        tokio::time::sleep(Duration::from_millis(250)).await;
        while rx.try_recv().is_ok() {}
        key_req.request();
        let after_480 = tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(frame) = rx.recv().await {
                if frame.key {
                    return frame;
                }
            }
            panic!("http mjpeg source closed after 640x480");
        })
        .await
        .expect("timed out waiting for keyframe after 640x480");
        assert_eq!(encoded_size(&after_480.bytes), Some((640u32, 360u32)));

        let _ = frame_tx.send(f1280x720);
        tokio::time::sleep(Duration::from_millis(350)).await;
        while rx.try_recv().is_ok() {}
        let active_frame = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("timed out waiting for frame after 1280x720")
            .expect("http mjpeg source closed after 1280x720");
        assert!(!active_frame.bytes.is_empty());
        key_req.request();
        let after_720 = tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(frame) = rx.recv().await {
                if frame.key {
                    return frame;
                }
            }
            panic!("http mjpeg source closed after 1280x720 key_req");
        })
        .await
        .expect("timed out waiting for keyframe after 1280x720");
        assert_eq!(encoded_size(&after_720.bytes), Some((640u32, 360u32)));

        let metrics = *encoder_metrics.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(metrics.encoder_spawns, 1u32);
        assert_eq!(metrics.encoder_restarts, 0u32);

        task.abort();
        let _ = task.await;
    }

    #[tokio::test]
    async fn low_rung_300kbps_syncs_h264_sps_fps_and_preserves_bpp_floor() {
        let profile = Profile { width: 1280, height: 720, fps: 24, bitrate: 900 };
        let encoder = detect_video_encoder_cached(&ffmpeg_bin(), cfg!(target_os = "macos")).unwrap();
        let (tx, mut rx) = tokio_mpsc::channel(64);
        let feedback = Arc::new(Mutex::new(Feedback::default()));
        let source_info = Arc::new(Mutex::new(None));
        let key_req = Arc::new(KeyRequest::new());
        let (_bwe_tx, bwe_rx) = watch::channel(BandwidthTarget { target_kbps: 300u32, suspended: false });
        let encoder_metrics = Arc::new(Mutex::new(EncoderMetrics::default()));
        let task = tokio::spawn(source_with_bwe(
            Source::Test,
            profile,
            1u64,
            false,
            tx,
            feedback,
            source_info.clone(),
            key_req,
            Some(bwe_rx),
            encoder_metrics.clone(),
        ));

        let first = tokio::time::timeout(Duration::from_secs(8), async {
            while let Some(frame) = rx.recv().await {
                if frame.key {
                    return frame;
                }
            }
            panic!("video source closed before first keyframe");
        })
        .await
        .expect("timed out waiting for first 300kbps keyframe");

        let (w, h, sps_fps) = encoded_sps_info(&first.bytes).expect("H.264 SPS must parse");
        assert_eq!((w, h), (640u32, 360u32));
        let metrics = *encoder_metrics.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(metrics.encoder_kbps, 300u32);
        assert_eq!(metrics.encoder_fps, 15u32);

        let declared_fps = if matches!(encoder, VideoEncoder::Libx264) {
            let fps = sps_fps.expect("x264 SPS must carry VUI timing_info FPS");
            assert!((fps - 15.0).abs() < 0.1, "expected SPS FPS 15, got {fps}");
            fps
        } else {
            f64::from(metrics.encoder_fps)
        };
        let bpp = (f64::from(metrics.encoder_kbps) * 1000.0)
            / (f64::from(w) * f64::from(h) * declared_fps);
        assert!(bpp >= 0.08, "300kbps bpp={bpp:.4} at {w}x{h}@{declared_fps}fps");

        task.abort();
        let _ = task.await;
    }

    #[tokio::test]
    async fn rung_upgrade_300_to_500kbps_keeps_pacing_synced_with_sps_until_restart() {
        let profile = Profile { width: 1280, height: 720, fps: 24, bitrate: 900 };
        let encoder = detect_video_encoder_cached(&ffmpeg_bin(), cfg!(target_os = "macos")).unwrap();
        let (tx, mut rx) = tokio_mpsc::channel(64);
        let feedback = Arc::new(Mutex::new(Feedback::default()));
        let source_info = Arc::new(Mutex::new(None));
        let key_req = Arc::new(KeyRequest::new());
        let (bwe_tx, bwe_rx) = watch::channel(BandwidthTarget { target_kbps: 300u32, suspended: false });
        let encoder_metrics = Arc::new(Mutex::new(EncoderMetrics::default()));
        let task = tokio::spawn(source_with_bwe(
            Source::Test,
            profile,
            1u64,
            false,
            tx,
            feedback,
            source_info,
            key_req.clone(),
            Some(bwe_rx),
            encoder_metrics.clone(),
        ));

        let first = tokio::time::timeout(Duration::from_secs(8), async {
            while let Some(frame) = rx.recv().await {
                if frame.key {
                    return frame;
                }
            }
            panic!("video source closed before initial 300kbps keyframe");
        })
        .await
        .expect("timed out waiting for initial 300kbps keyframe");
        let (w1, h1, sps_fps1) = encoded_sps_info(&first.bytes).expect("initial H.264 SPS must parse");
        assert_eq!((w1, h1), (640u32, 360u32));
        let m1 = *encoder_metrics.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(m1.encoder_kbps, 300u32);
        assert_eq!(m1.encoder_fps, 15u32);
        assert_eq!(m1.encoder_restarts, 0u32);
        if matches!(encoder, VideoEncoder::Libx264) {
            let fps = sps_fps1.expect("x264 SPS must carry VUI timing_info FPS");
            assert!((fps - 15.0).abs() < 0.1, "expected initial SPS FPS 15, got {fps}");
        }

        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let _ = bwe_tx.send(BandwidthTarget { target_kbps: 500u32, suspended: false });
                while rx.try_recv().is_ok() {}
                let m = *encoder_metrics.lock().unwrap_or_else(|e| e.into_inner());
                if m.target_kbps == 500u32 && m.target_fps == 20u32 {
                    return m;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        })
        .await
        .expect("BWE target did not step from 300kbps to 500kbps/20fps");

        let m_hold_start = *encoder_metrics.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(m_hold_start.encoder_kbps, 300u32);
        assert_eq!(m_hold_start.encoder_fps, 15u32);
        assert_eq!(m_hold_start.encoder_restarts, 0u32);

        tokio::time::sleep(Duration::from_millis(50)).await;
        while rx.try_recv().is_ok() {}
        let hold_start = Instant::now();
        let hold_window = Duration::from_millis(1400);
        let mut hold_frames = 0u32;
        loop {
            let elapsed = hold_start.elapsed();
            if elapsed >= hold_window {
                break;
            }
            if encoder_metrics.lock().unwrap_or_else(|e| e.into_inner()).encoder_restarts > 0u32 {
                break;
            }
            let rem = hold_window - elapsed;
            match tokio::time::timeout(rem, rx.recv()).await {
                Ok(Some(_frame)) => {
                    hold_frames = hold_frames.saturating_add(1u32);
                }
                Ok(None) => panic!("video source closed during 300->500 hold window"),
                Err(_) => break,
            }
        }
        let hold_elapsed_secs = hold_start.elapsed().as_secs_f64().max(0.1);
        let hold_fps = f64::from(hold_frames) / hold_elapsed_secs;
        let m_hold = *encoder_metrics.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(m_hold.encoder_restarts, 0u32);
        assert_eq!(m_hold.encoder_kbps, 300u32);
        assert_eq!(m_hold.encoder_fps, 15u32);
        assert!(
            (10.0..=17.5).contains(&hold_fps),
            "pacing FPS during 3s hold must stay synced with 15fps encoder, got {hold_fps:.2}"
        );

        let m_after = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let _ = bwe_tx.send(BandwidthTarget { target_kbps: 500u32, suspended: false });
                while rx.try_recv().is_ok() {}
                let m = *encoder_metrics.lock().unwrap_or_else(|e| e.into_inner());
                if m.encoder_restarts > 0u32 {
                    return m;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await;
        assert!(m_after.is_err(), "same-res 300->500 must NOT restart encoder");
        let m_final = *encoder_metrics.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(m_final.encoder_restarts, 0u32);
        assert_eq!(m_final.encoder_kbps, 300u32);
        assert_eq!(m_final.encoder_fps, 15u32);

        key_req.request();
        let after = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(frame) = rx.recv().await {
                if frame.key {
                    return frame;
                }
            }
            panic!("video source closed waiting for 300kbps keyframe");
        })
        .await
        .expect("timed out waiting for keyframe after same-res upgrade");
        let (w2, h2, sps_fps2) = encoded_sps_info(&after.bytes).expect("H.264 SPS must parse");
        assert_eq!((w2, h2), (640u32, 360u32));
        if matches!(encoder, VideoEncoder::Libx264) {
            let fps = sps_fps2.expect("x264 SPS must carry VUI timing_info FPS");
            assert!((fps - 15.0).abs() < 0.1, "expected SPS FPS to stay 15 without restart, got {fps}");
        }

        task.abort();
        let _ = task.await;
    }

    #[tokio::test]
    async fn source_with_bwe_converges_encoder_bitrate_on_non_severe_recovery() {
        let profile = Profile { width: 640, height: 360, fps: 24, bitrate: 800 };
        let (tx, mut rx) = tokio_mpsc::channel(64);
        let feedback = Arc::new(Mutex::new(Feedback::default()));
        let source_info = Arc::new(Mutex::new(None));
        let key_req = Arc::new(KeyRequest::new());
        let (bwe_tx, bwe_rx) = watch::channel(BandwidthTarget { target_kbps: 700u32, suspended: false });
        let encoder_metrics = Arc::new(Mutex::new(EncoderMetrics::default()));
        let task = tokio::spawn(source_with_bwe(
            Source::Test,
            profile,
            1u64,
            false,
            tx,
            feedback,
            source_info,
            key_req,
            Some(bwe_rx),
            encoder_metrics.clone(),
        ));

        let first = tokio::time::timeout(Duration::from_secs(8), async {
            while let Some(frame) = rx.recv().await {
                if frame.key {
                    return frame;
                }
            }
            panic!("video source closed before initial 700kbps keyframe");
        })
        .await
        .expect("timed out waiting for initial 700kbps keyframe");
        assert_eq!(encoded_size(&first.bytes), Some((640u32, 360u32)));
        assert_eq!(encoder_metrics.lock().unwrap_or_else(|e| e.into_inner()).encoder_kbps, 700u32);

        let target_reached = tokio::time::timeout(Duration::from_secs(26), async {
            loop {
                let _ = bwe_tx.send(BandwidthTarget { target_kbps: 800u32, suspended: false });
                while rx.try_recv().is_ok() {}
                let metrics = *encoder_metrics.lock().unwrap_or_else(|e| e.into_inner());
                if metrics.target_kbps == 800u32 {
                    return metrics;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        })
        .await
        .expect("BWE target did not step from 700 to 800 kbps");
        assert_eq!(target_reached.target_kbps, 800u32);

        // Hold past ENCODER_URGENT_RESTART_HOLD (1s) and confirm no restart at 640x360.
        let hold_until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < hold_until {
            while rx.try_recv().is_ok() {}
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let steady = *encoder_metrics.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(steady.encoder_kbps, 700u32);
        assert_eq!(steady.encoder_restarts, 0u32);

        task.abort();
        let _ = task.await;
    }

    #[test]
    fn adaptive_ladder_transitions_720p_540p_360p_240p_and_bwe_reasons() {
        for profiles in [&SW_BANDWIDTH_PROFILES[..], &HW_BANDWIDTH_PROFILES[..]] {
            for &rung in profiles {
                let expected = if rung.bitrate_kbps <= 200u32 {
                    (426u32, 240u32)
                } else if rung.bitrate_kbps < MIN_540P_BITRATE_KBPS {
                    (640u32, 360u32)
                } else if rung.bitrate_kbps < MIN_HD_BITRATE_KBPS {
                    (960u32, 540u32)
                } else {
                    (1280u32, 720u32)
                };
                assert_eq!(
                    encoder_size_for_rung(1280u32, 720u32, rung, rung.bitrate_kbps),
                    expected,
                    "rung {} ({} kbps)",
                    rung.id,
                    rung.bitrate_kbps
                );
            }
        }

        let t0 = Instant::now();
        let mut mgr = BandwidthProfileManager::new(true, 1500u32, 2500u32);
        let mut current = ActiveEncoderTarget {
            rung: mgr.current(),
            suspended: false,
        };
        assert_eq!(current.rung.id, 16u8);
        assert_eq!(encoder_size_for_rung(1280u32, 720u32, current.rung, current.rung.bitrate_kbps), (1280u32, 720u32));

        assert_eq!(
            apply_bwe_target(
                Some(&mut mgr),
                &mut current,
                BandwidthTarget { target_kbps: 800u32, suspended: false },
                true,
                t0,
            ),
            None
        );
        assert_eq!(
            apply_bwe_target(
                Some(&mut mgr),
                &mut current,
                BandwidthTarget { target_kbps: 800u32, suspended: false },
                true,
                t0 + Duration::from_secs(2),
            ),
            None
        );
        assert_eq!(
            apply_bwe_target(
                Some(&mut mgr),
                &mut current,
                BandwidthTarget { target_kbps: 800u32, suspended: false },
                true,
                t0 + Duration::from_secs(3),
            ),
            Some("bwe_down")
        );
        assert_eq!(current.rung.id, 9u8);
        assert_eq!(encoder_size_for_rung(1280u32, 720u32, current.rung, current.rung.bitrate_kbps), (960u32, 540u32));

        assert_eq!(
            apply_bwe_target(
                Some(&mut mgr),
                &mut current,
                BandwidthTarget { target_kbps: 500u32, suspended: false },
                true,
                t0 + Duration::from_secs(4),
            ),
            None
        );
        assert_eq!(
            apply_bwe_target(
                Some(&mut mgr),
                &mut current,
                BandwidthTarget { target_kbps: 800u32, suspended: false },
                true,
                t0 + Duration::from_secs(5),
            ),
            None
        );
        assert_eq!(
            apply_bwe_target(
                Some(&mut mgr),
                &mut current,
                BandwidthTarget { target_kbps: 500u32, suspended: false },
                true,
                t0 + Duration::from_secs(6),
            ),
            None
        );
        assert_eq!(
            apply_bwe_target(
                Some(&mut mgr),
                &mut current,
                BandwidthTarget { target_kbps: 500u32, suspended: false },
                true,
                t0 + Duration::from_secs(8),
            ),
            None
        );
        assert_eq!(
            apply_bwe_target(
                Some(&mut mgr),
                &mut current,
                BandwidthTarget { target_kbps: 500u32, suspended: false },
                true,
                t0 + Duration::from_secs(9),
            ),
            Some("bwe_down")
        );
        assert_eq!(current.rung.id, 6u8);
        assert_eq!(encoder_size_for_rung(1280u32, 720u32, current.rung, current.rung.bitrate_kbps), (640u32, 360u32));

        assert_eq!(
            apply_bwe_target(
                Some(&mut mgr),
                &mut current,
                BandwidthTarget { target_kbps: 100u32, suspended: false },
                true,
                t0 + Duration::from_secs(10),
            ),
            None
        );
        assert_eq!(
            apply_bwe_target(
                Some(&mut mgr),
                &mut current,
                BandwidthTarget { target_kbps: 100u32, suspended: false },
                true,
                t0 + Duration::from_secs(12),
            ),
            None
        );
        assert_eq!(
            apply_bwe_target(
                Some(&mut mgr),
                &mut current,
                BandwidthTarget { target_kbps: 100u32, suspended: false },
                true,
                t0 + Duration::from_secs(13),
            ),
            Some("bwe_down")
        );
        assert_eq!(current.rung.id, 2u8);
        assert_eq!(encoder_size_for_rung(1280u32, 720u32, current.rung, current.rung.bitrate_kbps), (426u32, 240u32));

        assert_eq!(
            apply_bwe_target(
                Some(&mut mgr),
                &mut current,
                BandwidthTarget { target_kbps: 100u32, suspended: true },
                true,
                t0 + Duration::from_secs(14),
            ),
            Some("bwe_suspend")
        );
        assert!(current.suspended);

        assert_eq!(
            apply_bwe_target(
                Some(&mut mgr),
                &mut current,
                BandwidthTarget { target_kbps: 100u32, suspended: false },
                true,
                t0 + Duration::from_secs(15),
            ),
            Some("bwe_resume")
        );
        assert!(!current.suspended);

        assert_eq!(
            apply_bwe_target(
                Some(&mut mgr),
                &mut current,
                BandwidthTarget { target_kbps: 1500u32, suspended: false },
                true,
                t0 + Duration::from_secs(16),
            ),
            None
        );
        assert_eq!(
            apply_bwe_target(
                Some(&mut mgr),
                &mut current,
                BandwidthTarget { target_kbps: 1500u32, suspended: false },
                true,
                t0 + Duration::from_secs(20),
            ),
            None
        );
        assert_eq!(
            apply_bwe_target(
                Some(&mut mgr),
                &mut current,
                BandwidthTarget { target_kbps: 1500u32, suspended: false },
                true,
                t0 + Duration::from_secs(21),
            ),
            Some("bwe_up")
        );
        assert!(current.rung.id > 2u8);
    }

    #[test]
    fn smaller_sources_are_never_upscaled_at_high_bitrates() {
        assert_eq!(
            encoder_size_for_rung(640u32, 360u32, SW_BANDWIDTH_PROFILES[18], 2500u32),
            (640u32, 360u32)
        );
        assert_eq!(
            encoder_size_for_rung(640u32, 480u32, HW_BANDWIDTH_PROFILES[15], 1500u32),
            (640u32, 480u32)
        );

        let hd_profile = Profile { width: 1280, height: 720, fps: 24, bitrate: 2500 };
        let probe_360p = VideoProbe {
            codec_name: "h264".into(),
            profile: "Baseline".into(),
            has_b_frames: 0,
            width: 640,
            height: 360,
            fps: Some(24.0),
            bit_rate_kbps: Some(500),
            pix_fmt: Some("yuv420p".into()),
        };
        assert_eq!(effective_transcode_size(hd_profile, Some(&probe_360p)), (640u32, 360u32));
        assert_eq!(build_video_filter(hd_profile, Some(&browser_probe_for_size(640u32, 360u32))), "fps=24,format=yuv420p");
    }

    #[test]
    fn should_reopen_browser_only_for_usable_smaller_late_frames() {
        let profile = Profile { width: 1280, height: 720, fps: 24, bitrate: 2500 };
        let canvas = fixed_canvas_profile(profile, None);

        let p360 = should_reopen_browser_for_late_frame(Some((640u32, 360u32)), profile, canvas).unwrap();
        assert_eq!((p360.width, p360.height), (640u32, 360u32));

        let portrait = should_reopen_browser_for_late_frame(Some((480u32, 640u32)), profile, canvas).unwrap();
        assert_eq!((portrait.width, portrait.height), (480u32, 640u32));

        let p108 = should_reopen_browser_for_late_frame(Some((192u32, 108u32)), profile, canvas).unwrap();
        assert_eq!((p108.width, p108.height), (192u32, 108u32));

        let portrait_108 = should_reopen_browser_for_late_frame(Some((108u32, 192u32)), profile, canvas).unwrap();
        assert_eq!((portrait_108.width, portrait_108.height), (108u32, 192u32));

        assert!(should_reopen_browser_for_late_frame(Some((1280u32, 720u32)), profile, canvas).is_none());
        assert!(should_reopen_browser_for_late_frame(Some((1920u32, 1080u32)), profile, canvas).is_none());
        assert!(should_reopen_browser_for_late_frame(Some((64u32, 36u32)), profile, canvas).is_none());
        assert!(should_reopen_browser_for_late_frame(None, profile, canvas).is_none());

        let canvas_360 = fixed_canvas_profile(profile, Some(360u32));
        assert!(should_reopen_browser_for_late_frame(Some((640u32, 360u32)), profile, canvas_360).is_none());
    }

    #[test]
    fn parse_y4m_dimensions_extracts_valid_header_and_rejects_invalid() {
        assert_eq!(parse_y4m_dimensions(b"YUV4MPEG2 W640 H360 F25:1 Ip\n"), Some((640u32, 360u32)));
        assert_eq!(parse_y4m_dimensions(b"YUV4MPEG2 W192 H108\n"), Some((192u32, 108u32)));
        assert_eq!(parse_y4m_dimensions(b"W640 H360\n"), None);
        assert_eq!(parse_y4m_dimensions(b"YUV4MPEG2 W0 H360\n"), None);
        assert_eq!(parse_y4m_dimensions(b"YUV4MPEG2 W640 H0\n"), None);
        assert_eq!(parse_y4m_dimensions(b"YUV4MPEG2 W640\n"), None);
        assert_eq!(parse_y4m_dimensions(&[0xFFu8, 0xFEu8]), None);
    }

    #[test]
    fn update_source_info_separates_target_from_applied_until_sps() {
        let initial_rung = HW_BANDWIDTH_PROFILES[15];
        let target_rung = HW_BANDWIDTH_PROFILES[8];
        assert_eq!(initial_rung.id, 16u8);
        assert_eq!(initial_rung.bitrate_kbps, 1500u32);
        assert_eq!(target_rung.id, 9u8);
        assert_eq!(target_rung.bitrate_kbps, 800u32);

        let mut initial_info = resolved_source_info(
            VideoMode::Transcode(VideoEncoder::Libx264),
            Profile { width: 1280, height: 720, fps: 30, bitrate: 2500 },
            None,
            usize::from(initial_rung.id),
            0u32,
            0u32,
        );
        apply_initial_bwe_rung_info(&mut initial_info, initial_rung);
        let source_info = Mutex::new(Some((1u64, initial_info)));
        let encoder_metrics = Mutex::new(EncoderMetrics::default());

        let p720 = Profile { width: 1280, height: 720, fps: initial_rung.fps, bitrate: initial_rung.bitrate_kbps };
        let mut init_pending = Some((p720, initial_rung.id, 0u32));
        apply_encoded_size_and_profile(&source_info, 1u64, 1280u32, 720u32, &mut init_pending);
        assert!(init_pending.is_none());

        update_source_info_and_metrics(
            &source_info,
            &encoder_metrics,
            1u64,
            ActiveEncoderTarget { rung: target_rung, suspended: false },
            target_rung.id,
            "bwe_down",
        );

        let mid = source_info.lock().unwrap_or_else(|e| e.into_inner()).unwrap().1;
        assert_eq!(mid.width, 1280u32);
        assert_eq!(mid.height, 720u32);
        assert_eq!(mid.kbps, Some(1500u32));
        assert_eq!(mid.level, 16u8);
        assert_eq!(mid.restarts, 0u32);
        assert_eq!(mid.target_tier, Some("540p"));
        assert_eq!(mid.target_kbps, Some(800u32));
        assert_eq!(mid.target_fps, Some(24u32));
        assert_eq!(mid.target_level, Some(9u8));
        assert_eq!(mid.reason, Some("bwe_down"));

        let p540 = Profile { width: 960, height: 540, fps: 24, bitrate: 800 };
        let mut restart_pending = Some((p540, 9u8, 1u32));
        apply_encoded_size_and_profile(&source_info, 1u64, 960u32, 540u32, &mut restart_pending);
        assert!(restart_pending.is_none());

        let after = source_info.lock().unwrap_or_else(|e| e.into_inner()).unwrap().1;
        assert_eq!(after.width, 960u32);
        assert_eq!(after.height, 540u32);
        assert_eq!(after.kbps, Some(800u32));
        assert_eq!(after.fps, 24u32);
        assert_eq!(after.level, 9u8);
        assert_eq!(after.restarts, 1u32);
        assert_eq!(after.target_tier, Some("540p"));
        assert_eq!(after.target_kbps, Some(800u32));
        assert_eq!(after.target_level, Some(9u8));
    }

    #[test]
    fn adapt_branch_uses_consistent_rung_level_before_and_after_sps() {
        let profile = Profile { width: 1280, height: 720, fps: 24, bitrate: 1800 };
        let mut current = ActiveEncoderTarget {
            rung: bandwidth_profile_for_adapt(profile, 0usize),
            suspended: false,
        };
        assert_eq!(current.rung.id, 9u8);

        let initial_info = resolved_source_info(
            VideoMode::Transcode(VideoEncoder::Libx264),
            profile,
            None,
            usize::from(current.rung.id),
            0u32,
            0u32,
        );
        assert_eq!(initial_info.level, 9u8);

        let source_info = Mutex::new(Some((1u64, initial_info)));
        let encoder_metrics = Mutex::new(EncoderMetrics::default());

        let mut init_pending = Some((profile, current.rung.id, 0u32));
        apply_encoded_size_and_profile(&source_info, 1u64, 1280u32, 720u32, &mut init_pending);
        assert!(init_pending.is_none());
        assert_eq!(source_info.lock().unwrap_or_else(|e| e.into_inner()).unwrap().1.level, 9u8);

        let (target_level, reason) = adapt_target_update(profile, 0usize, 1usize, &mut current);
        assert_eq!(target_level, 7u8);
        assert_eq!(current.rung.id, 7u8);
        assert_eq!(reason, "adapt_down");

        update_source_info_and_metrics(
            &source_info,
            &encoder_metrics,
            1u64,
            current,
            target_level,
            reason,
        );

        let mid = source_info.lock().unwrap_or_else(|e| e.into_inner()).unwrap().1;
        assert_eq!(mid.level, 9u8);
        assert_eq!(mid.target_level, Some(7u8));
        assert_eq!(mid.reason, Some("adapt_down"));
        assert_eq!(mid.restarts, 0u32);
        assert_eq!(mid.kbps, Some(1800u32));
        assert_eq!(mid.target_tier, Some("540p"));
        assert_eq!(encoder_metrics.lock().unwrap_or_else(|e| e.into_inner()).active_rung, 7u8);

        let next_profile = target_encoder_profile((1280u32, 720u32), current.rung, profile.bitrate);
        assert_eq!((next_profile.width, next_profile.height, next_profile.bitrate), (960u32, 540u32, 1400u32));

        let mut restart_pending = Some((next_profile, current.rung.id, 1u32));
        apply_encoded_size_and_profile(
            &source_info,
            1u64,
            next_profile.width,
            next_profile.height,
            &mut restart_pending,
        );
        assert!(restart_pending.is_none());

        let after = source_info.lock().unwrap_or_else(|e| e.into_inner()).unwrap().1;
        assert_eq!(after.level, 7u8);
        assert_eq!(after.target_level, Some(7u8));
        assert_eq!(after.restarts, 1u32);
        assert_eq!(after.width, 960u32);
        assert_eq!(after.height, 540u32);
        assert_eq!(after.kbps, Some(1400u32));

        let trace_line = format!(
            "mode=transcode w={} h={} fps={} kbps={} level={} restarts={} tier=540p reason={} target_level={}",
            after.width,
            after.height,
            after.fps,
            after.kbps.unwrap(),
            after.level,
            after.restarts,
            after.reason.unwrap(),
            after.target_level.unwrap(),
        );
        assert_eq!(super::super::trace::sanitize_detail(&trace_line), trace_line);
        assert!(trace_line.contains("level=7 ") && trace_line.contains("reason=adapt_down") && trace_line.ends_with("target_level=7"));

        let (up_level, up_reason) = adapt_target_update(profile, 1usize, 0usize, &mut current);
        assert_eq!((up_level, up_reason), (9u8, "adapt_up"));
        update_source_info_and_metrics(&source_info, &encoder_metrics, 1u64, current, up_level, up_reason);
        let up_profile = target_encoder_profile((1280u32, 720u32), current.rung, profile.bitrate);
        let mut up_pending = Some((up_profile, current.rung.id, 2u32));
        apply_encoded_size_and_profile(&source_info, 1u64, up_profile.width, up_profile.height, &mut up_pending);
        let recovered = source_info.lock().unwrap_or_else(|e| e.into_inner()).unwrap().1;
        assert_eq!(recovered.level, 9u8);
        assert_eq!(recovered.target_level, Some(9u8));
    }

    #[test]
    fn h264_profile_and_level_3_1_fit_720p_up_to_30fps_and_2500kbps() {
        let mb_fs: u32 = (1280u32 / 16u32) * (720u32 / 16u32);
        assert_eq!(mb_fs, 3600u32);
        assert!(mb_fs <= 3600u32);
        assert_eq!(mb_fs * 30u32, 108_000u32);
        assert!(mb_fs * 30u32 <= 108_000u32);

        let input = vec!["-i".to_owned(), "pipe:0".to_owned()];
        for (fps, bitrate) in [(24u32, 1500u32), (24u32, 2500u32), (30u32, 1500u32), (30u32, 2500u32)] {
            let profile = Profile { width: 1280, height: 720, fps, bitrate };
            for encoder in [VideoEncoder::Libx264, VideoEncoder::H264VideoToolbox] {
                let s_args = source_args_for(input.clone(), profile, encoder);
                assert!(s_args.windows(2).any(|w| w == ["-profile:v", "baseline"]));
                assert!(s_args.windows(2).any(|w| w == ["-level", "3.1"]));

                let p_args = persistent_encoder_args(profile, encoder);
                assert!(p_args.windows(2).any(|w| w == ["-profile:v", "baseline"]));
                assert!(p_args.windows(2).any(|w| w == ["-level", "3.1"]));
            }
        }
    }

    #[test]
    fn bandwidth_profile_manager_resolution_backoff_doubles_and_enforces_15s_gap() {
        let t0 = Instant::now();
        let mut mgr = BandwidthProfileManager::new(true, 900u32, 1500u32);
        assert_eq!(mgr.current().id, 10u8);

        // Same-tier 540p climb (900 -> 1100) takes 5s.
        assert_eq!(mgr.estimate(1500u32, t0), None);
        assert_eq!(mgr.estimate(1500u32, t0 + Duration::from_secs(5)).map(|p| p.id), Some(12u8));

        // 1st resolution upgrade (tier 2 -> tier 3, exp=0): 20s hold.
        assert_eq!(mgr.estimate(1500u32, t0 + Duration::from_secs(6)), None);
        assert_eq!(mgr.estimate(1500u32, t0 + Duration::from_secs(25)), None);
        assert_eq!(mgr.estimate(1500u32, t0 + Duration::from_secs(26)).map(|p| p.id), Some(16u8));

        // 1st downgrade (tier 3 -> tier 2, 3s hold): increments tier 3 backoff exp to 1.
        assert_eq!(mgr.estimate(1100u32, t0 + Duration::from_secs(30)), None);
        assert_eq!(mgr.estimate(1100u32, t0 + Duration::from_secs(32)), None);
        assert_eq!(mgr.estimate(1100u32, t0 + Duration::from_secs(33)).map(|p| p.id), Some(12u8));

        // 2nd resolution upgrade (exp=1): 40s hold.
        assert_eq!(mgr.estimate(1500u32, t0 + Duration::from_secs(34)), None);
        assert_eq!(mgr.estimate(1500u32, t0 + Duration::from_secs(73)), None);
        assert_eq!(mgr.estimate(1500u32, t0 + Duration::from_secs(74)).map(|p| p.id), Some(16u8));

        // 2nd downgrade: increments tier 3 backoff exp to 2.
        assert_eq!(mgr.estimate(1100u32, t0 + Duration::from_secs(80)), None);
        assert_eq!(mgr.estimate(1100u32, t0 + Duration::from_secs(83)).map(|p| p.id), Some(12u8));

        // 3rd resolution upgrade (exp=2): 80s hold.
        assert_eq!(mgr.estimate(1500u32, t0 + Duration::from_secs(84)), None);
        assert_eq!(mgr.estimate(1500u32, t0 + Duration::from_secs(163)), None);
        assert_eq!(mgr.estimate(1500u32, t0 + Duration::from_secs(164)).map(|p| p.id), Some(16u8));

        // 120s calm decays tier 3 backoff exp from 2 -> 1.
        assert_eq!(mgr.estimate(1500u32, t0 + Duration::from_secs(165)), None);
        assert_eq!(mgr.estimate(1500u32, t0 + Duration::from_secs(285)), None);
        assert_eq!(mgr.tier_backoff_exp[3usize], 1u32);

        // Downgrade bumps exp 1 -> 2 (not 3), so next upgrade needs 80s (not 160s).
        assert_eq!(mgr.estimate(1100u32, t0 + Duration::from_secs(290)), None);
        assert_eq!(mgr.estimate(1100u32, t0 + Duration::from_secs(293)).map(|p| p.id), Some(12u8));
        assert_eq!(mgr.estimate(1500u32, t0 + Duration::from_secs(294)), None);
        assert_eq!(mgr.estimate(1500u32, t0 + Duration::from_secs(373)), None);
        assert_eq!(mgr.estimate(1500u32, t0 + Duration::from_secs(374)).map(|p| p.id), Some(16u8));

        // 15s minimum gap between resolution changes blocks an upgrade even after 20s hold.
        let mut gap_mgr = BandwidthProfileManager::new(true, 1100u32, 1500u32);
        gap_mgr.last_res_change = Some(t0 + Duration::from_secs(10));
        assert_eq!(gap_mgr.estimate(1500u32, t0), None);
        assert_eq!(gap_mgr.estimate(1500u32, t0 + Duration::from_secs(20)), None);
        assert_eq!(gap_mgr.estimate(1500u32, t0 + Duration::from_secs(24)), None);
        assert_eq!(gap_mgr.estimate(1500u32, t0 + Duration::from_secs(25)).map(|p| p.id), Some(16u8));
    }

    #[test]
    fn bwe_and_profile_manager_3min_calltrace_simulation_has_zero_oscillation_and_low_restarts() {
        use super::super::bwe::{
            GccEstimator, RrFeedback, SentPacketHistory, TwccFeedback, TwccPacketReport,
        };

        let dims = (1280u32, 720u32);
        let max_kbps = 1500u32;
        let t0 = Instant::now();

        // Part A: 180s simulation of calltrace 223732748:
        // 20 TWCC/s (7 pkts/fb) with ~3 missing/reordered pkts/s + RR fraction_lost=0 every 1s.
        let mut gcc_a = GccEstimator::new();
        gcc_a.set_max_kbps(max_kbps + 48u32);
        let mut mgr_a = BandwidthProfileManager::new(false, gcc_a.video_target_kbps(), max_kbps);
        let mut enc_a = initial_encoder_profile(dims, mgr_a.current(), max_kbps);
        let mut tracker_a = EncoderRestartTracker::default();
        let mut history = SentPacketHistory::new();
        let mut restarts_a = 0u32;
        let mut seq = 1u16;
        let mut fb_idx = 0u64;

        for tick in 0..3600u64 {
            let now = t0 + Duration::from_millis(tick * 50u64);
            let base_seq = seq;
            let mut reports = Vec::with_capacity(7usize);
            for p in 0..7u64 {
                let sent_at = now - Duration::from_millis((7u64 - p) * 6u64);
                history.record(seq, sent_at, 1200usize, true);
                let lost = p == 6u64 && fb_idx % 7u64 == 0u64;
                reports.push(TwccPacketReport {
                    seq,
                    received: !lost,
                    arrival_us: if lost {
                        None
                    } else {
                        Some(((tick * 50u64 + p * 6u64) * 1000u64) as i64)
                    },
                });
                seq = seq.wrapping_add(1u16);
            }
            let fb = TwccFeedback {
                sender_ssrc: 1u32,
                media_ssrc: 2u32,
                base_seq,
                fb_pkt_count: (fb_idx & 0xffu64) as u8,
                reference_time_us: (tick * 50_000u64) as i64,
                reports,
            };
            gcc_a.on_twcc(&fb, &history, now);
            fb_idx = fb_idx.saturating_add(1u64);

            if tick % 20u64 == 0u64 {
                gcc_a.on_rr(
                    &RrFeedback {
                        fraction_lost: 0u8,
                        cum_lost: 0i32,
                        jitter: 0u32,
                        lsr: 0u32,
                        dlsr: 0u32,
                        rtt_ms: Some(40u32),
                    },
                    now,
                );
            }

            let _ = mgr_a.estimate(gcc_a.video_target_kbps(), now);
            let target = ActiveEncoderTarget { rung: mgr_a.current(), suspended: false };
            if let Some(next) = tracker_a.poll(target, enc_a, dims, max_kbps, now) {
                enc_a = next;
                restarts_a = restarts_a.saturating_add(1u32);
            }
        }
        assert_eq!(restarts_a, 0u32);
        assert_eq!((enc_a.width, enc_a.height, enc_a.fps), (1280u32, 720u32, 24u32));

        // Part B: 180s simulation with real 5s congestion (fraction_lost=64 for 5s, then 175s clean).
        let mut gcc_b = GccEstimator::new();
        gcc_b.set_max_kbps(max_kbps + 48u32);
        let mut mgr_b = BandwidthProfileManager::new(false, gcc_b.video_target_kbps(), max_kbps);
        let mut enc_b = initial_encoder_profile(dims, mgr_b.current(), max_kbps);
        let mut tracker_b = EncoderRestartTracker::default();
        let mut downgrades_b = 0u32;
        let mut restarts_b = 0u32;

        for sec in 0..180u64 {
            let now = t0 + Duration::from_secs(sec);
            let fraction_lost: u8 = if sec < 5u64 { 64u8 } else { 0u8 };
            gcc_b.on_rr(
                &RrFeedback {
                    fraction_lost,
                    cum_lost: 0i32,
                    jitter: 0u32,
                    lsr: 0u32,
                    dlsr: 0u32,
                    rtt_ms: Some(40u32),
                },
                now,
            );
            let prev_tier = resolution_tier(mgr_b.current());
            if let Some(next_rung) = mgr_b.estimate(gcc_b.video_target_kbps(), now) {
                if resolution_tier(next_rung) < prev_tier {
                    downgrades_b = downgrades_b.saturating_add(1u32);
                }
            }
            let target = ActiveEncoderTarget { rung: mgr_b.current(), suspended: false };
            if let Some(next) = tracker_b.poll(target, enc_b, dims, max_kbps, now) {
                enc_b = next;
                restarts_b = restarts_b.saturating_add(1u32);
            }
        }
        assert_eq!(downgrades_b, 1u32);
        assert!(restarts_b <= 3u32, "expected <= 3 restarts (down + stepped recovery), got {restarts_b}");
        assert_eq!((enc_b.width, enc_b.height, enc_b.fps), (1280u32, 720u32, 24u32));
    }

    #[tokio::test]
    async fn overlapped_encoder_restart_on_resolution_downgrade_streams_without_long_gap() {
        let profile = Profile { width: 1280, height: 720, fps: 24, bitrate: 1500 };
        let (tx, mut rx) = tokio_mpsc::channel(64);
        let feedback = Arc::new(Mutex::new(Feedback::default()));
        let source_info = Arc::new(Mutex::new(None));
        let key_req = Arc::new(KeyRequest::new());
        let (bwe_tx, bwe_rx) = watch::channel(BandwidthTarget { target_kbps: 1500u32, suspended: false });
        let encoder_metrics = Arc::new(Mutex::new(EncoderMetrics::default()));
        let task = tokio::spawn(source_with_bwe(
            Source::Test,
            profile,
            1u64,
            false,
            tx,
            feedback,
            source_info.clone(),
            key_req,
            Some(bwe_rx),
            encoder_metrics.clone(),
        ));

        let first = tokio::time::timeout(Duration::from_secs(8), async {
            while let Some(frame) = rx.recv().await {
                if frame.key {
                    return frame;
                }
            }
            panic!("video source closed before initial 720p keyframe");
        })
        .await
        .expect("timed out waiting for initial 720p keyframe");
        assert_eq!(encoded_size(&first.bytes), Some((1280u32, 720u32)));
        assert_eq!(encoder_metrics.lock().unwrap_or_else(|e| e.into_inner()).encoder_restarts, 0u32);

        let _ = bwe_tx.send(BandwidthTarget { target_kbps: 500u32, suspended: false });
        let mut last_frame_at = Instant::now();
        let mut max_gap = Duration::ZERO;
        let mut bwe_tick = tokio::time::interval(Duration::from_millis(250));
        bwe_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        let switched = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                tokio::select! {
                    _ = bwe_tick.tick() => {
                        let _ = bwe_tx.send(BandwidthTarget { target_kbps: 500u32, suspended: false });
                    }
                    maybe_frame = rx.recv() => {
                        let frame = maybe_frame.expect("video source closed during overlapped downgrade");
                        let now = Instant::now();
                        let gap = now.saturating_duration_since(last_frame_at);
                        if gap > max_gap {
                            max_gap = gap;
                        }
                        last_frame_at = now;
                        let m = *encoder_metrics.lock().unwrap_or_else(|e| e.into_inner());
                        let info_size = source_info
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .map(|(_, info)| (info.width, info.height));
                        if m.encoder_restarts >= 1u32
                            && info_size == Some((640u32, 360u32))
                            && frame.key
                            && encoded_size(&frame.bytes) == Some((640u32, 360u32))
                        {
                            return (m, info_size);
                        }
                    }
                }
            }
        })
        .await
        .expect("timed out waiting for overlapped 720p->360p handoff");

        assert_eq!(switched.0.encoder_restarts, 1u32);
        assert_eq!(switched.1, Some((640u32, 360u32)));
        assert!(
            max_gap < Duration::from_millis(1500),
            "inter-frame gap during overlapped restart exceeded 1500ms: {max_gap:?}"
        );

        task.abort();
        let _ = task.await;
    }

}
