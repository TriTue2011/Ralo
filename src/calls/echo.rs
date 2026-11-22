//! Level-based echo gate matching the Python speaker/microphone path.
use std::{collections::VecDeque, time::{Duration, Instant}};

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
}
