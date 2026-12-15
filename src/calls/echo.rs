//! Level-based echo gate matching the Python speaker/microphone path.
use std::{collections::VecDeque, f32::consts::TAU, time::{Duration, Instant}};

const THRESHOLD: f64 = 180.0;
const HOLD: Duration = Duration::from_millis(250);
pub const DUPLEX_SETTLE: Duration = Duration::from_millis(800);

#[derive(Clone, Copy, PartialEq)]
pub struct Settings {
    classic: bool,
    delay: (Duration, Duration),
    ratio: f64,
}

impl Settings {
    pub fn for_devices(devices: &serde_json::Value, duplex: bool, delay: (u64, u64), ratio: f64) -> Option<Self> {
        let classic = devices["echo_guard"] == true;
        let delay = devices["echo_delay_min_ms"].as_u64().zip(devices["echo_delay_max_ms"].as_u64()).unwrap_or(delay);
        let ratio = devices["echo_ratio"].as_f64().unwrap_or(ratio);
        (classic || duplex && delay.1 > 0).then(|| Self {
            classic, delay: (Duration::from_millis(delay.0), Duration::from_millis(delay.1)), ratio,
        })
    }
}

fn rms(samples: impl Iterator<Item = i16>) -> f64 {
    let (sum, count) = samples.fold((0.0, 0), |(sum, count), sample| (sum + f64::from(sample).powi(2), count + 1));
    (sum / f64::from(count.max(1))).sqrt()
}

pub struct Gate {
    pub settings: Settings,
    until: Option<Instant>,
    history: VecDeque<(Instant, f64)>,
    pub suppressed: u64,
    pub delayed: u64,
    pub passed_double: u64,
}

impl Gate {
    pub fn new(settings: Settings) -> Self {
        Self { settings, until: None, history: VecDeque::new(), suppressed: 0, delayed: 0, passed_double: 0 }
    }

    pub fn note_far(&mut self, pcm: &[u8], now: Instant) {
        let level = rms(pcm.chunks_exact(2).map(|p| i16::from_le_bytes([p[0], p[1]])));
        if level >= THRESHOLD { self.until = Some(now + HOLD); }
        if !self.settings.delay.1.is_zero() {
            self.history.push_back((now, level));
            let keep = self.settings.delay.1 + Duration::from_millis(500);
            while self.history.front().is_some_and(|(at, _)| now.duration_since(*at) > keep) {
                self.history.pop_front();
            }
        }
    }

    pub fn blocked(&mut self, mic: &[i16], now: Instant) -> bool {
        if self.settings.classic && self.until.is_some_and(|until| now < until) {
            self.suppressed += 1;
            return true;
        }
        let (lo, hi) = self.settings.delay;
        let peak = self.history.iter().filter(|(at, _)| (lo..=hi).contains(&now.duration_since(*at)))
            .map(|(_, level)| *level).fold(0.0, f64::max);
        if peak < THRESHOLD { return false; }
        if rms(mic.iter().copied()) < self.settings.ratio * peak {
            self.suppressed += 1;
            self.delayed += 1;
            true
        } else {
            self.passed_double += 1;
            false
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EchoMode {
    Apm,
    Gate,
}

fn parse_echo_mode(value: Option<&str>) -> EchoMode {
    match value {
        Some(v) => match v.trim().to_ascii_lowercase().as_str() {
            "gate" | "legacy" | "0" | "off" | "false" => EchoMode::Gate,
            _ => EchoMode::Apm,
        },
        None => EchoMode::Apm,
    }
}

pub fn mode_from_env() -> EchoMode {
    parse_echo_mode(std::env::var("ZALO_PC_ECHO_MODE").ok().as_deref())
}

const APM_FRAME_SAMPLES: usize = 320;
const APM_HOP_SAMPLES: usize = 160;
const APM_FFT_SIZE: usize = 512;
const APM_FFT_BINS: usize = APM_FFT_SIZE / 2 + 1;
const APM_TAP_LEN: usize = 256;
const APM_FAR_RING_SIZE: usize = 16_384;
const APM_FAR_RING_MASK: usize = APM_FAR_RING_SIZE - 1;
const APM_MAX_DELAY_SAMPLES: usize = 12_800;
const APM_SUB_DECIM: usize = 8;
const APM_FAR_SUB_SIZE: usize = 2_048;
const APM_FAR_SUB_MASK: usize = APM_FAR_SUB_SIZE - 1;
const APM_SUB_WIN: usize = 160;
const APM_PCM_SCALE: f32 = 1.0 / 32_768.0;
const APM_HPF_ALPHA: f32 = 0.969;

fn fft_radix2(re: &mut [f32; APM_FFT_SIZE], im: &mut [f32; APM_FFT_SIZE], inverse: bool) {
    let mut j = 0usize;
    for i in 1..APM_FFT_SIZE {
        let mut bit = APM_FFT_SIZE >> 1;
        while (j & bit) != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    let sign: f32 = if inverse { 1.0 } else { -1.0 };
    let mut len = 2usize;
    while len <= APM_FFT_SIZE {
        let half = len >> 1;
        let angle: f32 = sign * TAU / (len as f32);
        let (w_sin, w_cos) = angle.sin_cos();
        let mut start = 0usize;
        while start < APM_FFT_SIZE {
            let mut wr = 1.0_f32;
            let mut wi = 0.0_f32;
            for k in 0..half {
                let i1 = start + k;
                let i2 = i1 + half;
                let tr = wr * re[i2] - wi * im[i2];
                let ti = wr * im[i2] + wi * re[i2];
                re[i2] = re[i1] - tr;
                im[i2] = im[i1] - ti;
                re[i1] += tr;
                im[i1] += ti;
                let next_wr = wr * w_cos - wi * w_sin;
                wi = wr * w_sin + wi * w_cos;
                wr = next_wr;
            }
            start += len;
        }
        len <<= 1;
    }

    if inverse {
        let scale = 1.0_f32 / (APM_FFT_SIZE as f32);
        for i in 0..APM_FFT_SIZE {
            re[i] *= scale;
            im[i] *= scale;
        }
    }
}

/// Pure-Rust 16 kHz / 20 ms full-duplex Audio Processing Module:
/// 80 Hz HPF, bulk delay estimator + two-path NLMS AEC, soft RES, and 512-pt FFT Wiener NS.
pub struct FullDuplexApm {
    pub settings: Settings,
    pub erle_db: f64,
    pub frames_processed: u64,
    pub estimated_delay_ms: f64,
    pub suppressed: u64,
    pub passed_double: u64,

    hp_far_x: f32,
    hp_far_y: f32,
    hp_mic_x: f32,
    hp_mic_y: f32,

    far_ring: Vec<f32>,
    far_write: usize,
    far_total: u64,

    far_sub_ring: Vec<f32>,
    far_sub_write: usize,
    far_sub_acc: f32,
    far_sub_cnt: usize,

    mic_sub_hist: VecDeque<f32>,
    mic_sub_acc: f32,
    mic_sub_cnt: usize,

    w_fg: [f32; APM_TAP_LEN],
    w_bg: [f32; APM_TAP_LEN],
    window_offset: usize,
    delay_initialized: bool,
    pending_delay: Option<usize>,
    frames_since_delay_check: u32,
    bg_better_streak: u8,

    mic_pow_smooth: f64,
    err_pow_smooth: f64,
    res_gain: f32,

    win: [f32; APM_FRAME_SAMPLES],
    ns_in: VecDeque<f32>,
    ns_out: VecDeque<f32>,
    ns_ola: [f32; APM_FRAME_SAMPLES],
    psd_smooth: [f32; APM_FFT_BINS],
    noise_psd: [f32; APM_FFT_BINS],
    cur_min: [f32; APM_FFT_BINS],
    prev_min: [f32; APM_FFT_BINS],
    prev_clean_psd: [f32; APM_FFT_BINS],
    min_hop_cnt: usize,
    ns_hops: u64,

    mic_hp_scratch: Vec<f32>,
    far_scratch: Vec<f32>,
    e_fg_scratch: Vec<f32>,
    e_bg_scratch: Vec<f32>,
    res_scratch: Vec<f32>,
}

impl FullDuplexApm {
    pub fn new(settings: Settings) -> Self {
        let mut win = [0.0_f32; APM_FRAME_SAMPLES];
        for (n, slot) in win.iter_mut().enumerate() {
            let hann = 0.5_f32 * (1.0_f32 - (TAU * (n as f32) / (APM_FRAME_SAMPLES as f32)).cos());
            *slot = hann.sqrt();
        }
        Self {
            settings,
            erle_db: 0.0,
            frames_processed: 0,
            estimated_delay_ms: 0.0,
            suppressed: 0,
            passed_double: 0,

            hp_far_x: 0.0,
            hp_far_y: 0.0,
            hp_mic_x: 0.0,
            hp_mic_y: 0.0,

            far_ring: vec![0.0_f32; APM_FAR_RING_SIZE],
            far_write: 0,
            far_total: 0,

            far_sub_ring: vec![0.0_f32; APM_FAR_SUB_SIZE],
            far_sub_write: 0,
            far_sub_acc: 0.0,
            far_sub_cnt: 0,

            mic_sub_hist: VecDeque::from(vec![0.0_f32; APM_SUB_WIN]),
            mic_sub_acc: 0.0,
            mic_sub_cnt: 0,

            w_fg: [0.0_f32; APM_TAP_LEN],
            w_bg: [0.0_f32; APM_TAP_LEN],
            window_offset: 0,
            delay_initialized: false,
            pending_delay: None,
            frames_since_delay_check: 0,
            bg_better_streak: 0,

            mic_pow_smooth: 0.0,
            err_pow_smooth: 0.0,
            res_gain: 1.0,

            win,
            ns_in: VecDeque::from(vec![0.0_f32; APM_HOP_SAMPLES]),
            ns_out: VecDeque::with_capacity(APM_FRAME_SAMPLES * 2),
            ns_ola: [0.0_f32; APM_FRAME_SAMPLES],
            psd_smooth: [0.0_f32; APM_FFT_BINS],
            noise_psd: [0.0_f32; APM_FFT_BINS],
            cur_min: [0.0_f32; APM_FFT_BINS],
            prev_min: [0.0_f32; APM_FFT_BINS],
            prev_clean_psd: [0.0_f32; APM_FFT_BINS],
            min_hop_cnt: 0,
            ns_hops: 0,

            mic_hp_scratch: Vec::with_capacity(APM_FRAME_SAMPLES),
            far_scratch: Vec::with_capacity(APM_FRAME_SAMPLES + APM_TAP_LEN),
            e_fg_scratch: Vec::with_capacity(APM_FRAME_SAMPLES),
            e_bg_scratch: Vec::with_capacity(APM_FRAME_SAMPLES),
            res_scratch: Vec::with_capacity(APM_FRAME_SAMPLES),
        }
    }

    pub fn note_far(&mut self, pcm: &[u8]) {
        for p in pcm.chunks_exact(2) {
            let sample = i16::from_le_bytes([p[0], p[1]]);
            let x = (sample as f32) * APM_PCM_SCALE;
            let y = x - self.hp_far_x + APM_HPF_ALPHA * self.hp_far_y;
            self.hp_far_x = x;
            self.hp_far_y = y;

            self.far_ring[self.far_write & APM_FAR_RING_MASK] = y;
            self.far_write = (self.far_write + 1) & APM_FAR_RING_MASK;
            self.far_total = self.far_total.saturating_add(1);

            self.far_sub_acc += y;
            self.far_sub_cnt += 1;
            if self.far_sub_cnt == APM_SUB_DECIM {
                self.far_sub_ring[self.far_sub_write & APM_FAR_SUB_MASK] = self.far_sub_acc * 0.125_f32;
                self.far_sub_write = (self.far_sub_write + 1) & APM_FAR_SUB_MASK;
                self.far_sub_acc = 0.0;
                self.far_sub_cnt = 0;
            }
        }
    }

    fn estimate_delay(&mut self) {
        let avail_samples = self.far_total.min(APM_FAR_RING_SIZE as u64) as usize;
        let avail_sub = (avail_samples / APM_SUB_DECIM).min(APM_FAR_SUB_SIZE - 48);
        if avail_sub <= APM_SUB_WIN {
            return;
        }
        let max_lag_sub = (APM_MAX_DELAY_SAMPLES / APM_SUB_DECIM).min(avail_sub - APM_SUB_WIN);
        if max_lag_sub == 0 {
            return;
        }

        let mut mic_sub = [0.0_f32; APM_SUB_WIN];
        let mut e_mic = 0.0_f32;
        for (dst, &src) in mic_sub.iter_mut().zip(self.mic_sub_hist.iter()) {
            *dst = src;
            e_mic += src * src;
        }
        if e_mic < 1e-6_f32 {
            return;
        }

        let cur_lag_sub = ((self.window_offset + 48) / APM_SUB_DECIM).min(max_lag_sub);
        let mut cur_corr = 0.0_f32;
        let mut best_corr = 0.0_f32;
        let mut best_lag = 0usize;

        let mut e_far = 0.0_f32;
        for m in 0..APM_SUB_WIN {
            let f = self.far_sub_ring[self.far_sub_write.wrapping_sub(1 + m) & APM_FAR_SUB_MASK];
            e_far += f * f;
        }

        for lag in 0..=max_lag_sub {
            if lag > 0 {
                let old_f = self.far_sub_ring[self.far_sub_write.wrapping_sub(lag) & APM_FAR_SUB_MASK];
                let new_f = self.far_sub_ring[self.far_sub_write.wrapping_sub(lag + APM_SUB_WIN) & APM_FAR_SUB_MASK];
                e_far = (e_far + new_f * new_f - old_f * old_f).max(0.0_f32);
            }
            if e_far < 1e-6_f32 {
                continue;
            }
            let mut dot = 0.0_f32;
            for m in 0..APM_SUB_WIN {
                let f = self.far_sub_ring[self.far_sub_write.wrapping_sub(1 + m + lag) & APM_FAR_SUB_MASK];
                dot += mic_sub[APM_SUB_WIN - 1 - m] * f;
            }
            let corr = dot / (e_mic * e_far + 1e-12_f32).sqrt();
            if lag == cur_lag_sub {
                cur_corr = corr;
            }
            if corr > best_corr {
                best_corr = corr;
                best_lag = lag;
            }
        }

        if best_corr > 0.35_f32 && (best_corr > 0.50_f32 || e_mic < 2.5_f32 * e_far || self.erle_db < 3.0) {
            let cand_samples = best_lag * APM_SUB_DECIM;
            let matches_pending = self.pending_delay.is_some_and(|prev| prev.abs_diff(cand_samples) <= 48);
            let strong_override = self.delay_initialized && best_corr > 0.70_f32 && best_corr > cur_corr + 0.15_f32;
            let accept = (!self.delay_initialized && best_corr > 0.55_f32)
                || matches_pending
                || strong_override
                || (best_corr > 0.60_f32 && self.erle_db < 4.0);
            self.pending_delay = Some(cand_samples);

            if accept {
                let new_offset = cand_samples.saturating_sub(48);
                if !self.delay_initialized || new_offset.abs_diff(self.window_offset) > 32 {
                    self.w_bg.fill(0.0_f32);
                    if !self.delay_initialized || self.erle_db < 3.0 || strong_override {
                        self.w_fg.fill(0.0_f32);
                        self.mic_pow_smooth = 0.0;
                        self.err_pow_smooth = 0.0;
                        self.erle_db = 0.0;
                    }
                    self.window_offset = new_offset;
                    self.delay_initialized = true;
                }
                self.estimated_delay_ms = (cand_samples as f64) / 16.0_f64;
            }
        }
    }

    fn run_ns_hops(&mut self) {
        while self.ns_in.len() >= APM_FRAME_SAMPLES {
            let mut re = [0.0_f32; APM_FFT_SIZE];
            let mut im = [0.0_f32; APM_FFT_SIZE];
            for k in 0..APM_FRAME_SAMPLES {
                re[k] = self.ns_in[k] * self.win[k];
            }
            fft_radix2(&mut re, &mut im, false);

            let mut mag2_arr = [0.0_f32; APM_FFT_BINS];
            let mut gamma_arr = [0.0_f32; APM_FFT_BINS];
            for k in 0..APM_FFT_BINS {
                let mag2 = re[k] * re[k] + im[k] * im[k];
                mag2_arr[k] = mag2;
                if self.ns_hops == 0 {
                    self.psd_smooth[k] = mag2;
                    self.cur_min[k] = mag2;
                    self.prev_min[k] = mag2;
                    self.noise_psd[k] = mag2;
                } else {
                    self.psd_smooth[k] = 0.75_f32 * self.psd_smooth[k] + 0.25_f32 * mag2;
                    if self.psd_smooth[k] < self.cur_min[k] {
                        self.cur_min[k] = self.psd_smooth[k];
                    }
                    let min_est = self.cur_min[k].min(self.prev_min[k]) * 2.4_f32;
                    if mag2 < 3.0_f32 * self.noise_psd[k] {
                        self.noise_psd[k] = 0.92_f32 * self.noise_psd[k] + 0.08_f32 * mag2;
                    }
                    if self.noise_psd[k] > min_est * 1.35_f32 || min_est < self.noise_psd[k] {
                        self.noise_psd[k] = 0.88_f32 * self.noise_psd[k] + 0.12_f32 * min_est;
                    }
                }
                gamma_arr[k] = mag2 / (self.noise_psd[k] + 1e-12_f32);
            }

            let mut gains = [1.0_f32; APM_FFT_BINS];
            for k in 0..APM_FFT_BINS {
                let g_left = if k > 0 { gamma_arr[k - 1] } else { gamma_arr[0] };
                let g_right = if k + 1 < APM_FFT_BINS { gamma_arr[k + 1] } else { gamma_arr[APM_FFT_BINS - 1] };
                let gamma_sm = 0.25_f32 * g_left + 0.50_f32 * gamma_arr[k] + 0.25_f32 * g_right;
                let npsd = self.noise_psd[k] + 1e-12_f32;
                let xi = 0.90_f32 * (self.prev_clean_psd[k] / npsd) + 0.10_f32 * (gamma_sm - 1.8_f32).max(0.0_f32);
                let g = (xi / (xi + 1.8_f32)).clamp(0.15_f32, 1.0_f32);
                gains[k] = g;
                self.prev_clean_psd[k] = g * g * mag2_arr[k];
            }

            self.ns_hops = self.ns_hops.saturating_add(1);
            self.min_hop_cnt += 1;
            if self.min_hop_cnt >= 30 {
                self.prev_min = self.cur_min;
                self.cur_min = self.psd_smooth;
                self.min_hop_cnt = 0;
            }

            re[0] *= gains[0];
            im[0] *= gains[0];
            let nyq = APM_FFT_SIZE / 2;
            re[nyq] *= gains[nyq];
            im[nyq] *= gains[nyq];
            for k in 1..nyq {
                let g = gains[k];
                re[k] *= g;
                im[k] *= g;
                let conj = APM_FFT_SIZE - k;
                re[conj] *= g;
                im[conj] *= g;
            }
            fft_radix2(&mut re, &mut im, true);

            for k in 0..APM_FRAME_SAMPLES {
                self.ns_ola[k] += re[k] * self.win[k];
            }
            for &sample in &self.ns_ola[..APM_HOP_SAMPLES] {
                self.ns_out.push_back(sample);
            }
            self.ns_ola.copy_within(APM_HOP_SAMPLES..APM_FRAME_SAMPLES, 0);
            self.ns_ola[APM_HOP_SAMPLES..APM_FRAME_SAMPLES].fill(0.0_f32);
            self.ns_in.drain(..APM_HOP_SAMPLES);
        }
    }

    pub fn process_mic(&mut self, samples: &mut [i16]) -> bool {
        let n = samples.len();
        if n == 0 {
            return false;
        }
        self.frames_processed = self.frames_processed.saturating_add(1);

        // Stage 0: 80 Hz high-pass filter + 2 kHz decimation history
        self.mic_hp_scratch.clear();
        self.mic_hp_scratch.reserve(n);
        for &s in samples.iter() {
            let x = (s as f32) * APM_PCM_SCALE;
            let y = x - self.hp_mic_x + APM_HPF_ALPHA * self.hp_mic_y;
            self.hp_mic_x = x;
            self.hp_mic_y = y;
            self.mic_hp_scratch.push(y);

            self.mic_sub_acc += y;
            self.mic_sub_cnt += 1;
            if self.mic_sub_cnt == APM_SUB_DECIM {
                self.mic_sub_hist.pop_front();
                self.mic_sub_hist.push_back(self.mic_sub_acc * 0.125_f32);
                self.mic_sub_acc = 0.0;
                self.mic_sub_cnt = 0;
            }
        }

        // Stage 1a: Periodic / adaptive bulk delay estimation
        self.frames_since_delay_check += 1;
        if !self.delay_initialized
            || (self.erle_db < 6.0 && self.frames_since_delay_check >= 4)
            || self.frames_since_delay_check >= 15
        {
            self.estimate_delay();
            self.frames_since_delay_check = 0;
        }

        // Stage 1b: Two-path NLMS AEC (256 taps = 16 ms around window_offset)
        let total_len = n + APM_TAP_LEN;
        self.far_scratch.clear();
        self.far_scratch.reserve(total_len);
        for m in 0..total_len {
            let age = self.window_offset + m;
            let v = self.far_ring[self.far_write.wrapping_sub(1 + age) & APM_FAR_RING_MASK];
            self.far_scratch.push(v);
        }

        self.e_fg_scratch.clear();
        self.e_fg_scratch.resize(n, 0.0_f32);
        self.e_bg_scratch.clear();
        self.e_bg_scratch.resize(n, 0.0_f32);

        let mut mic_pow = 0.0_f64;
        let mut err_fg_pow = 0.0_f64;
        let mut y_fg_pow = 0.0_f64;
        for i in 0..n {
            let d = self.mic_hp_scratch[i];
            mic_pow += f64::from(d) * f64::from(d);
            let x_slice = &self.far_scratch[(n - 1 - i)..(n - 1 - i + APM_TAP_LEN)];
            let mut y_fg = 0.0_f32;
            for k in 0..APM_TAP_LEN {
                y_fg += self.w_fg[k] * x_slice[k];
            }
            let e_fg = d - y_fg;
            self.e_fg_scratch[i] = e_fg;
            err_fg_pow += f64::from(e_fg) * f64::from(e_fg);
            y_fg_pow += f64::from(y_fg) * f64::from(y_fg);
        }

        let inv_n = 1.0_f64 / (n as f64);
        mic_pow *= inv_n;
        err_fg_pow *= inv_n;
        y_fg_pow *= inv_n;

        let double_talk = y_fg_pow > 1e-6_f64 && err_fg_pow > 1.2_f64 * y_fg_pow && self.erle_db >= 6.0;
        let mu = if double_talk { 0.05_f32 } else { 0.35_f32 };

        let mut err_bg_pow = 0.0_f64;
        let mut y_bg_pow = 0.0_f64;
        let mut far_pow = 0.0_f64;
        for i in 0..n {
            let d = self.mic_hp_scratch[i];
            let x_slice = &self.far_scratch[(n - 1 - i)..(n - 1 - i + APM_TAP_LEN)];
            let mut x_pow = 0.0_f32;
            let mut y_bg = 0.0_f32;
            for k in 0..APM_TAP_LEN {
                let xv = x_slice[k];
                x_pow += xv * xv;
                y_bg += self.w_bg[k] * xv;
            }
            far_pow += f64::from(x_slice[0]) * f64::from(x_slice[0]);
            let e_bg = d - y_bg;
            self.e_bg_scratch[i] = e_bg;
            err_bg_pow += f64::from(e_bg) * f64::from(e_bg);
            y_bg_pow += f64::from(y_bg) * f64::from(y_bg);
            if x_pow > 256.0_f32 * 1e-6_f32 {
                let step = mu * e_bg / (x_pow + 1e-3_f32);
                for k in 0..APM_TAP_LEN {
                    self.w_bg[k] = (self.w_bg[k] + step * x_slice[k]).clamp(-2.0_f32, 2.0_f32);
                }
            }
        }
        err_bg_pow *= inv_n;
        y_bg_pow *= inv_n;
        far_pow *= inv_n;

        let aligned_bg = (mic_pow - err_bg_pow) > 0.15_f64 * y_bg_pow && y_bg_pow <= 1.35_f64 * mic_pow + 1e-8_f64;
        let use_bg = if !double_talk && aligned_bg && err_bg_pow < 0.90_f64 * err_fg_pow && err_bg_pow < 0.85_f64 * mic_pow {
            self.w_fg = self.w_bg;
            self.bg_better_streak = 0;
            true
        } else {
            if double_talk && err_bg_pow < 0.45_f64 * err_fg_pow && aligned_bg {
                self.bg_better_streak = self.bg_better_streak.saturating_add(1);
            } else {
                self.bg_better_streak = 0;
            }
            if self.bg_better_streak >= 3 {
                self.w_fg = self.w_bg;
                self.bg_better_streak = 0;
                true
            } else {
                if err_bg_pow > 1.6_f64 * err_fg_pow + 1e-7_f64 {
                    self.w_bg = self.w_fg;
                }
                false
            }
        };

        let (err_out_pow, y_out_pow) = if use_bg { (err_bg_pow, y_bg_pow) } else { (err_fg_pow, y_fg_pow) };
        let dtd_ratio = err_out_pow / (y_out_pow + 1e-9_f64);
        if y_out_pow > 1e-6_f64 && dtd_ratio < 0.35_f64 {
            self.mic_pow_smooth = 0.85_f64 * self.mic_pow_smooth + 0.15_f64 * mic_pow;
            self.err_pow_smooth = 0.85_f64 * self.err_pow_smooth + 0.15_f64 * err_out_pow;
            if self.mic_pow_smooth > 1e-8_f64 {
                self.erle_db = 10.0_f64 * (self.mic_pow_smooth / (self.err_pow_smooth + 1e-12_f64)).log10();
            }
        }

        // Stage 2: Soft Residual Echo Suppressor (preserves double-talk)
        if y_out_pow > 1e-5_f64 && dtd_ratio < 0.25_f64 {
            let t = ((dtd_ratio - 0.05_f64) / 0.20_f64).clamp(0.0_f64, 1.0_f64) as f32;
            let target = 0.25_f32 + 0.75_f32 * t;
            self.res_gain = 0.7_f32 * self.res_gain + 0.3_f32 * target;
        } else {
            self.res_gain = 1.0_f32;
        }

        self.res_scratch.clear();
        self.res_scratch.reserve(n);
        if use_bg {
            for &e in &self.e_bg_scratch {
                self.res_scratch.push(e * self.res_gain);
            }
        } else {
            for &e in &self.e_fg_scratch {
                self.res_scratch.push(e * self.res_gain);
            }
        }

        // Stage 3: 512-pt Radix-2 FFT + Decision-Directed Wiener Noise Suppression
        for &v in &self.res_scratch {
            self.ns_in.push_back(v);
        }
        self.run_ns_hops();

        let mut out_pow = 0.0_f64;
        for (i, dst) in samples.iter_mut().enumerate() {
            let v = self.ns_out.pop_front().unwrap_or(self.res_scratch[i]);
            out_pow += f64::from(v) * f64::from(v);
            *dst = (v * 32_768.0_f32).round().clamp(-32_768.0_f32, 32_767.0_f32) as i16;
        }
        out_pow *= inv_n;

        let far_rms_i16 = far_pow.sqrt() * 32_768.0_f64;
        let out_rms_i16 = out_pow.sqrt() * 32_768.0_f64;
        if far_rms_i16 >= THRESHOLD || y_out_pow > 1e-6_f64 {
            if double_talk || (dtd_ratio >= 0.35_f64 && out_rms_i16 >= THRESHOLD) {
                self.passed_double = self.passed_double.saturating_add(1);
            } else if self.erle_db >= 6.0 || self.res_gain < 0.75_f32 {
                self.suppressed = self.suppressed.saturating_add(1);
            }
        }

        false
    }
}

pub enum EchoProcessor {
    Apm(FullDuplexApm),
    LegacyGate(Gate),
}

impl EchoProcessor {
    pub fn new(settings: Settings, mode: EchoMode) -> Self {
        match mode {
            EchoMode::Apm => Self::Apm(FullDuplexApm::new(settings)),
            EchoMode::Gate => Self::LegacyGate(Gate::new(settings)),
        }
    }

    pub fn settings(&self) -> Settings {
        match self {
            Self::Apm(apm) => apm.settings,
            Self::LegacyGate(gate) => gate.settings,
        }
    }

    pub fn note_far(&mut self, pcm: &[u8], now: Instant) {
        match self {
            Self::Apm(apm) => apm.note_far(pcm),
            Self::LegacyGate(gate) => gate.note_far(pcm, now),
        }
    }

    pub fn process_mic(&mut self, samples: &mut [i16], now: Instant) -> bool {
        match self {
            Self::Apm(apm) => apm.process_mic(samples),
            Self::LegacyGate(gate) => gate.blocked(samples, now),
        }
    }

    pub fn stats(&self) -> (u64, u64, u64, f64) {
        match self {
            Self::Apm(apm) => (apm.suppressed, 0, apm.passed_double, apm.erle_db),
            Self::LegacyGate(gate) => (gate.suppressed, gate.delayed, gate.passed_double, 0.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn synthetic_far_end_and_double_talk_match_python_boundaries() {
        let at = Instant::now();
        let far = 200i16.to_le_bytes().repeat(320);
        for classic in [true,false] {
            let mut gate = Gate::new(Settings::for_devices(&serde_json::json!({"echo_guard":classic}),true,(300,750),2.0).unwrap());
            gate.note_far(&far,at);
            assert_eq!(gate.blocked(&[200;320],at+Duration::from_millis(249)), classic);
            assert!(!gate.blocked(&[200;320],at+Duration::from_millis(250)));
            assert!(gate.blocked(&[399;320],at+Duration::from_millis(300)));
            assert!(!gate.blocked(&[400;320],at+Duration::from_millis(500)));
            assert!(gate.blocked(&[399;320],at+Duration::from_millis(750)));
            assert!(!gate.blocked(&[200;320],at+Duration::from_millis(751)));
            assert_eq!((gate.suppressed, gate.delayed, gate.passed_double),(2+u64::from(classic),2,1));
        }
    }
    #[test]
    fn independent_python_pcm_vectors_match() {
        let vectors:serde_json::Value=serde_json::from_str(include_str!("../../tests/contract/m11-pcm-adapt-vectors.json")).unwrap();
        let at=Instant::now();
        for classic in [true,false] {
            let mut gate=Gate::new(Settings::for_devices(&serde_json::json!({"echo_guard":classic}),true,(300,750),2.0).unwrap());
            gate.note_far(&200i16.to_le_bytes().repeat(320),at);
            for vector in vectors["echo"].as_array().unwrap().iter().filter(|v|v["classic"]==classic) {
                let mic=[vector["level"].as_i64().unwrap() as i16;320];
                assert_eq!(gate.blocked(&mic,at+Duration::from_millis(vector["ms"].as_u64().unwrap())),vector["blocked"].as_bool().unwrap());
            }
        }
    }

    struct Lcg(u64);
    impl Lcg {
        fn next_f32(&mut self) -> f32 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (((self.0 >> 32) as u32) as f32) / (u32::MAX as f32)
        }
        fn next_bipolar(&mut self) -> f32 {
            self.next_f32() * 2.0_f32 - 1.0_f32
        }
        fn next_gauss(&mut self, std_dev: f32) -> f32 {
            // Central Limit Theorem approximation (sum of 12 uniforms - 6 has unit variance)
            let mut sum = 0.0_f32;
            for _ in 0..12 {
                sum += self.next_f32();
            }
            (sum - 6.0_f32) * std_dev
        }
    }

    fn gen_speech_like(n: usize, amp: f32, seed: u64, f0: f32, f1: f32, f2: f32) -> Vec<i16> {
        let mut rng = Lcg(seed);
        let mut out = Vec::with_capacity(n);
        let mut p1 = 0.0_f32;
        let mut p2 = 0.0_f32;
        let mut p3 = 0.0_f32;
        for i in 0..n {
            let t = (i as f32) / 16_000.0_f32;
            let env = 0.5_f32 + 0.5_f32 * (TAU * 3.0_f32 * t).sin();
            p1 += TAU * (f0 + 40.0_f32 * (TAU * 2.3_f32 * t).sin()) / 16_000.0_f32;
            p2 += TAU * f1 / 16_000.0_f32;
            p3 += TAU * f2 / 16_000.0_f32;
            let sig = 0.5_f32 * p1.sin() + 0.3_f32 * p2.sin() + 0.2_f32 * p3.sin() + 0.15_f32 * rng.next_bipolar();
            out.push((amp * env * sig).round().clamp(-32_767.0_f32, 32_767.0_f32) as i16);
        }
        out
    }

    fn pcm_to_le(samples: &[i16]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(samples.len() * 2);
        for &s in samples {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        bytes
    }

    fn test_settings() -> Settings {
        Settings::for_devices(&serde_json::json!({}), true, (40, 500), 1.5).unwrap()
    }

    #[test]
    fn echo_mode_parsing_and_processor_routing() {
        assert_eq!(parse_echo_mode(None), EchoMode::Apm);
        assert_eq!(parse_echo_mode(Some("apm")), EchoMode::Apm);
        assert_eq!(parse_echo_mode(Some("gate")), EchoMode::Gate);
        assert_eq!(parse_echo_mode(Some(" Legacy ")), EchoMode::Gate);
        assert_eq!(parse_echo_mode(Some("0")), EchoMode::Gate);
        assert_eq!(parse_echo_mode(Some("OFF")), EchoMode::Gate);
        assert_eq!(parse_echo_mode(Some("false")), EchoMode::Gate);

        let proc = EchoProcessor::new(test_settings(), EchoMode::Apm);
        assert!(matches!(proc, EchoProcessor::Apm(_)));
        assert_eq!(proc.stats(), (0, 0, 0, 0.0));
    }

    #[test]
    fn apm_cancels_delayed_room_echo_by_at_least_15db() {
        let mut apm = FullDuplexApm::new(test_settings());
        let frames = 100usize;
        let far = gen_speech_like(frames * APM_FRAME_SAMPLES, 10_000.0_f32, 42, 180.0_f32, 540.0_f32, 1120.0_f32);
        let rir = [0.45_f32, 0.25_f32, -0.15_f32, 0.10_f32, -0.05_f32, 0.03_f32, 0.02_f32, -0.01_f32];
        let delay_samples = 640usize;
        let mut mic = vec![0i16; far.len()];
        for i in 0..far.len() {
            let mut acc = 0.0_f32;
            for (k, &h) in rir.iter().enumerate() {
                if i >= delay_samples + k {
                    acc += h * (far[i - delay_samples - k] as f32);
                }
            }
            mic[i] = acc.round().clamp(-32_767.0_f32, 32_767.0_f32) as i16;
        }

        let mut in_rms_sum = 0.0_f64;
        let mut out_rms_sum = 0.0_f64;
        let mut eval_count = 0usize;
        for f in 0..frames {
            let s = f * APM_FRAME_SAMPLES;
            let e = s + APM_FRAME_SAMPLES;
            let far_bytes = pcm_to_le(&far[s..e]);
            apm.note_far(&far_bytes);
            let mut frame = mic[s..e].to_vec();
            let in_r = rms(frame.iter().copied());
            assert!(!apm.process_mic(&mut frame));
            let out_r = rms(frame.iter().copied());
            if f >= 70 {
                in_rms_sum += in_r;
                out_rms_sum += out_r;
                eval_count += 1;
            }
        }
        let atten_db = 20.0_f64 * ((in_rms_sum / (eval_count as f64)) / (out_rms_sum / (eval_count as f64)).max(1e-9_f64)).log10();
        assert!(atten_db >= 15.0_f64, "expected >= 15 dB echo attenuation, got {atten_db:.2} dB");
        assert!(apm.erle_db >= 15.0_f64, "expected ERLE >= 15 dB, got {:.2} dB", apm.erle_db);
    }

    #[test]
    fn apm_preserves_near_end_speech_during_double_talk() {
        let mut apm = FullDuplexApm::new(test_settings());
        let frames = 120usize;
        let far = gen_speech_like(frames * APM_FRAME_SAMPLES, 9_000.0_f32, 7, 165.0_f32, 490.0_f32, 1050.0_f32);
        let near = gen_speech_like(frames * APM_FRAME_SAMPLES, 7_000.0_f32, 99, 235.0_f32, 710.0_f32, 1480.0_f32);
        let rir = [0.45_f32, 0.25_f32, -0.15_f32, 0.10_f32, -0.05_f32, 0.03_f32, 0.02_f32, -0.01_f32];
        let mut mic = vec![0i16; far.len()];
        for i in 0..far.len() {
            let mut acc = 0.0_f32;
            for (k, &h) in rir.iter().enumerate() {
                if i >= 640 + k {
                    acc += h * (far[i - 640 - k] as f32);
                }
            }
            if i >= 60 * APM_FRAME_SAMPLES {
                acc += near[i] as f32;
            }
            mic[i] = acc.round().clamp(-32_767.0_f32, 32_767.0_f32) as i16;
        }

        let mut near_rms_sum = 0.0_f64;
        let mut out_rms_sum = 0.0_f64;
        let mut eval_count = 0usize;
        for f in 0..frames {
            let s = f * APM_FRAME_SAMPLES;
            let e = s + APM_FRAME_SAMPLES;
            apm.note_far(&pcm_to_le(&far[s..e]));
            let mut frame = mic[s..e].to_vec();
            assert!(!apm.process_mic(&mut frame));
            if f >= 75 {
                near_rms_sum += rms(near[s..e].iter().copied());
                out_rms_sum += rms(frame.iter().copied());
                eval_count += 1;
            }
        }
        let near_avg = near_rms_sum / (eval_count as f64);
        let out_avg = out_rms_sum / (eval_count as f64);
        assert!(out_avg >= 0.70_f64 * near_avg, "double-talk speech cut too much: out={out_avg:.1}, near={near_avg:.1}");
        assert!(apm.passed_double > 0, "expected double-talk counter to increment");
    }

    #[test]
    fn apm_suppresses_stationary_noise_without_cutting_voice() {
        let mut apm = FullDuplexApm::new(test_settings());
        let frames = 120usize;
        let mut rng = Lcg(123);
        let noise: Vec<i16> = (0..frames * APM_FRAME_SAMPLES)
            .map(|_| rng.next_gauss(800.0_f32).round().clamp(-32_767.0_f32, 32_767.0_f32) as i16)
            .collect();
        let voice = gen_speech_like(frames * APM_FRAME_SAMPLES, 6_000.0_f32, 55, 180.0_f32, 540.0_f32, 1120.0_f32);
        let silence = vec![0u8; APM_FRAME_SAMPLES * 2];

        let mut noise_in_sum = 0.0_f64;
        let mut noise_out_sum = 0.0_f64;
        let mut noise_cnt = 0usize;
        let mut voice_in_sum = 0.0_f64;
        let mut voice_out_sum = 0.0_f64;
        let mut voice_cnt = 0usize;

        for f in 0..frames {
            let s = f * APM_FRAME_SAMPLES;
            let e = s + APM_FRAME_SAMPLES;
            apm.note_far(&silence);
            let mut frame: Vec<i16> = if f < 60 {
                noise[s..e].to_vec()
            } else {
                (s..e).map(|i| (i32::from(noise[i]) + i32::from(voice[i])).clamp(-32_767, 32_767) as i16).collect()
            };
            let in_r = rms(frame.iter().copied());
            assert!(!apm.process_mic(&mut frame));
            let out_r = rms(frame.iter().copied());
            if (30..60).contains(&f) {
                noise_in_sum += in_r;
                noise_out_sum += out_r;
                noise_cnt += 1;
            } else if f >= 70 {
                voice_in_sum += rms(voice[s..e].iter().copied());
                voice_out_sum += out_r;
                voice_cnt += 1;
            }
        }
        let noise_atten_db = 20.0_f64 * ((noise_in_sum / (noise_cnt as f64)) / (noise_out_sum / (noise_cnt as f64)).max(1e-9_f64)).log10();
        let voice_in_avg = voice_in_sum / (voice_cnt as f64);
        let voice_out_avg = voice_out_sum / (voice_cnt as f64);
        assert!(noise_atten_db >= 5.0_f64, "expected >= 5 dB noise suppression, got {noise_atten_db:.2} dB");
        assert!(voice_out_avg >= 0.70_f64 * voice_in_avg, "voice cut too much: out={voice_out_avg:.1}, in={voice_in_avg:.1}");
    }

    #[test]
    fn apm_finds_large_bulk_delay_automatically() {
        let mut apm = FullDuplexApm::new(test_settings());
        let frames = 120usize;
        let far = gen_speech_like(frames * APM_FRAME_SAMPLES, 10_000.0_f32, 11, 180.0_f32, 540.0_f32, 1120.0_f32);
        let rir = [0.45_f32, 0.25_f32, -0.15_f32, 0.10_f32, -0.05_f32, 0.03_f32, 0.02_f32, -0.01_f32];
        let delay_samples = 4803usize; // ~300.2 ms, unaligned to frame or 8x boundary
        let mut mic = vec![0i16; far.len()];
        for i in 0..far.len() {
            let mut acc = 0.0_f32;
            for (k, &h) in rir.iter().enumerate() {
                if i >= delay_samples + k {
                    acc += h * (far[i - delay_samples - k] as f32);
                }
            }
            mic[i] = acc.round().clamp(-32_767.0_f32, 32_767.0_f32) as i16;
        }

        let mut in_rms_sum = 0.0_f64;
        let mut out_rms_sum = 0.0_f64;
        let mut eval_count = 0usize;
        for f in 0..frames {
            let s = f * APM_FRAME_SAMPLES;
            let e = s + APM_FRAME_SAMPLES;
            apm.note_far(&pcm_to_le(&far[s..e]));
            let mut frame = mic[s..e].to_vec();
            let in_r = rms(frame.iter().copied());
            assert!(!apm.process_mic(&mut frame));
            let out_r = rms(frame.iter().copied());
            if f >= 85 {
                in_rms_sum += in_r;
                out_rms_sum += out_r;
                eval_count += 1;
            }
        }
        let atten_db = 20.0_f64 * ((in_rms_sum / (eval_count as f64)) / (out_rms_sum / (eval_count as f64)).max(1e-9_f64)).log10();
        assert!((apm.estimated_delay_ms - 300.2_f64).abs() <= 10.0_f64, "estimated delay {:.1} ms not near 300.2 ms", apm.estimated_delay_ms);
        assert!(atten_db >= 15.0_f64, "expected >= 15 dB attenuation at 300ms delay, got {atten_db:.2} dB");
    }
}
