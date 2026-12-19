//! Bandwidth estimation (GCC), RTCP TWCC/RR feedback parsing, and audio-priority packet pacing.

use std::collections::VecDeque;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const PACE_MULTIPLIER: f64 = 2.5;
pub const MAX_QUEUE_MS: u64 = 2000;
pub const DEFAULT_INITIAL_BWE_KBPS: u32 = 1500;
pub const DEFAULT_MAX_BWE_KBPS: u32 = 2548; // 2500 video + 48 audio reserve
const RTT_OVERUSE_MS: f64 = 300.0;

const MAX_SENT_HISTORY: usize = 1024;
const SENT_HISTORY_MAX_AGE: Duration = Duration::from_secs(10);
const NTP_UNIX_EPOCH_OFFSET_SECS: u64 = 2_208_988_800;
const TWCC_LOSS_WINDOW: Duration = Duration::from_secs(1);
const TWCC_LOSS_MIN_PACKETS: usize = 20;
const TWCC_LOSS_MAX_ENTRIES: usize = 512;
const TWCC_REORDER_GRACE_MIN_MS: f64 = 80.0;
const TWCC_REORDER_GRACE_MAX_MS: f64 = 250.0;
const TWCC_RR_FRESH_WINDOW: Duration = Duration::from_secs(3);
const TWCC_RR_CLEAN_MAX_LOSS: f64 = 0.02;
const TWCC_RR_CONTRADICTION_CEIL: f64 = 0.25;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TwccPacketReport {
    pub seq: u16,
    pub received: bool,
    pub arrival_us: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TwccFeedback {
    pub sender_ssrc: u32,
    pub media_ssrc: u32,
    pub base_seq: u16,
    pub fb_pkt_count: u8,
    pub reference_time_us: i64,
    pub reports: Vec<TwccPacketReport>,
}

/// Parse an RTCP Transport-Wide CC feedback packet (`PT=205`, `FMT=15`) from a compound RTCP buffer.
pub fn parse_twcc_feedback(mut packets: &[u8]) -> Option<TwccFeedback> {
    while packets.len() >= 4 {
        let b0 = packets[0];
        if (b0 >> 6) != 2 {
            return None;
        }
        let pt = packets[1];
        let len_words = usize::from(u16::from_be_bytes([packets[2], packets[3]]));
        let pkt_len = (len_words + 1) * 4;
        if pkt_len > packets.len() {
            return None;
        }
        let pkt = &packets[..pkt_len];

        if pt == 205 && (b0 & 31) == 15 && pkt_len >= 20 {
            let end = if (b0 & 0x20) != 0 {
                let pad = usize::from(pkt[pkt_len - 1]);
                if pad == 0 || pad > pkt_len - 20 {
                    return None;
                }
                pkt_len - pad
            } else {
                pkt_len
            };

            let sender_ssrc = u32::from_be_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]);
            let media_ssrc = u32::from_be_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]);
            let base_seq = u16::from_be_bytes([pkt[12], pkt[13]]);
            let pkt_status_count = usize::from(u16::from_be_bytes([pkt[14], pkt[15]]));

            let mut ref_time_raw =
                (i32::from(pkt[16]) << 16) | (i32::from(pkt[17]) << 8) | i32::from(pkt[18]);
            if (pkt[16] & 0x80) != 0 {
                ref_time_raw |= !0x00ff_ffff_i32;
            }
            let reference_time_us = i64::from(ref_time_raw) * 64_000;
            let fb_pkt_count = pkt[19];

            let mut offset = 20usize;
            let mut statuses: Vec<u8> = Vec::with_capacity(pkt_status_count.min(4096));

            while statuses.len() < pkt_status_count {
                if offset + 2 > end {
                    return None;
                }
                let chunk = u16::from_be_bytes([pkt[offset], pkt[offset + 1]]);
                offset += 2;

                if (chunk & 0x8000) == 0 {
                    let symbol = ((chunk >> 13) & 0x03) as u8;
                    let run = usize::from(chunk & 0x1fff);
                    if run == 0 {
                        return None;
                    }
                    let take = run.min(pkt_status_count - statuses.len());
                    for _ in 0..take {
                        statuses.push(symbol);
                    }
                } else if (chunk & 0xc000) == 0x8000 {
                    for i in 0..14usize {
                        if statuses.len() >= pkt_status_count {
                            break;
                        }
                        let symbol = if ((chunk >> (13 - i)) & 1) != 0 { 1u8 } else { 0u8 };
                        statuses.push(symbol);
                    }
                } else {
                    for i in 0..7usize {
                        if statuses.len() >= pkt_status_count {
                            break;
                        }
                        let shift = 12 - 2 * i;
                        let symbol = ((chunk >> shift) & 0x03) as u8;
                        statuses.push(symbol);
                    }
                }
            }

            let mut cur_time_us = reference_time_us;
            let mut reports = Vec::with_capacity(statuses.len());

            for (i, &sym) in statuses.iter().enumerate() {
                let seq = base_seq.wrapping_add(i as u16);
                match sym {
                    0 => reports.push(TwccPacketReport {
                        seq,
                        received: false,
                        arrival_us: None,
                    }),
                    1 => {
                        if offset + 1 > end {
                            return None;
                        }
                        let delta_us = i64::from(pkt[offset]) * 250;
                        offset += 1;
                        cur_time_us += delta_us;
                        reports.push(TwccPacketReport {
                            seq,
                            received: true,
                            arrival_us: Some(cur_time_us),
                        });
                    }
                    2 => {
                        if offset + 2 > end {
                            return None;
                        }
                        let raw = i16::from_be_bytes([pkt[offset], pkt[offset + 1]]);
                        offset += 2;
                        cur_time_us += i64::from(raw) * 250;
                        reports.push(TwccPacketReport {
                            seq,
                            received: true,
                            arrival_us: Some(cur_time_us),
                        });
                    }
                    _ => reports.push(TwccPacketReport {
                        seq,
                        received: true,
                        arrival_us: None,
                    }),
                }
            }

            return Some(TwccFeedback {
                sender_ssrc,
                media_ssrc,
                base_seq,
                fb_pkt_count,
                reference_time_us,
                reports,
            });
        }

        packets = &packets[pkt_len..];
    }

    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RrFeedback {
    pub fraction_lost: u8,
    pub cum_lost: i32,
    pub jitter: u32,
    pub lsr: u32,
    pub dlsr: u32,
    pub rtt_ms: Option<u32>,
}

/// Return the current middle 32-bit NTP timestamp (`16` bits seconds, `16` bits fraction).
pub fn current_ntp_mid() -> u32 {
    let dur = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO);
    let secs = dur.as_secs().wrapping_add(NTP_UNIX_EPOCH_OFFSET_SECS);
    let subsec_nanos = dur.subsec_nanos();
    ((secs as u32) << 16)
        | (((u64::from(subsec_nanos) * 65536u64) / 1_000_000_000u64) as u32)
}

/// Parse the last matching RTCP SR/RR report block (`PT=200/201`) addressed to `own_ssrc`.
pub fn parse_rr_feedback(
    mut packets: &[u8],
    own_ssrc: u32,
    now_ntp_mid: u32,
) -> Option<RrFeedback> {
    let mut result = None;
    let own_bytes = own_ssrc.to_be_bytes();

    while packets.len() >= 4 {
        if (packets[0] >> 6) != 2 {
            break;
        }
        let len_words = usize::from(u16::from_be_bytes([packets[2], packets[3]]));
        let pkt_len = (len_words + 1) * 4;
        let Some(pkt) = packets.get(..pkt_len) else {
            break;
        };

        let pt = pkt[1];
        if pt == 200 || pt == 201 {
            let base = if pt == 200 { 28usize } else { 8usize };
            let rc = usize::from(pkt[0] & 31);
            for i in 0..rc {
                let start = base + i * 24;
                let Some(block) = pkt.get(start..start + 24) else {
                    break;
                };
                if block[..4] == own_bytes {
                    let fraction_lost = block[4];
                    let mut cum_lost =
                        (i32::from(block[5]) << 16) | (i32::from(block[6]) << 8) | i32::from(block[7]);
                    if (block[5] & 0x80) != 0 {
                        cum_lost |= !0x00ff_ffff_i32;
                    }
                    let jitter = u32::from_be_bytes([block[12], block[13], block[14], block[15]]);
                    let lsr = u32::from_be_bytes([block[16], block[17], block[18], block[19]]);
                    let dlsr = u32::from_be_bytes([block[20], block[21], block[22], block[23]]);
                    let rtt_ms = if lsr != 0 {
                        let delta = now_ntp_mid.wrapping_sub(lsr).wrapping_sub(dlsr);
                        let ms = ((u64::from(delta) * 1000u64) >> 16) as u32;
                        if ms < 10_000 { Some(ms) } else { None }
                    } else {
                        None
                    };
                    result = Some(RrFeedback {
                        fraction_lost,
                        cum_lost,
                        jitter,
                        lsr,
                        dlsr,
                        rtt_ms,
                    });
                }
            }
        }

        packets = &packets[pkt_len..];
    }

    result
}

#[derive(Clone, Copy, Debug)]
pub struct SentPacket {
    pub seq: u16,
    pub sent_at: Instant,
    pub bytes: usize,
    pub is_video: bool,
}

/// Bounded recent history of sent packets indexed by transport-wide sequence number.
#[derive(Debug, Default)]
pub struct SentPacketHistory {
    packets: VecDeque<SentPacket>,
}

impl SentPacketHistory {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&mut self, seq: u16, sent_at: Instant, bytes: usize, is_video: bool) {
        while let Some(front) = self.packets.front() {
            if self.packets.len() >= MAX_SENT_HISTORY
                || sent_at.saturating_duration_since(front.sent_at) > SENT_HISTORY_MAX_AGE
            {
                self.packets.pop_front();
            } else {
                break;
            }
        }
        self.packets.push_back(SentPacket {
            seq,
            sent_at,
            bytes,
            is_video,
        });
    }

    pub fn lookup(&self, seq: u16) -> Option<&SentPacket> {
        self.packets.iter().rev().find(|p| p.seq == seq)
    }
}

#[derive(Clone, Copy, Debug)]
struct TwccSeqOutcome {
    seq: u16,
    reported_at: Instant,
    received: bool,
    in_flight_until: Option<Instant>,
}

/// Google Congestion Control (GCC) style AIMD bandwidth estimator with video suspend hysteresis.
#[derive(Debug, Clone)]
pub struct GccEstimator {
    est_kbps: f64,
    min_kbps: u32,
    max_kbps: u32,
    audio_reserve_kbps: u32,
    suspend_kbps: u32,
    resume_kbps: u32,
    suspend_hold: Duration,
    resume_hold: Duration,
    trend_ms: f64,
    rtt_ms: Option<f64>,
    last_dec: Option<Instant>,
    last_inc: Option<Instant>,
    below_suspend_since: Option<Instant>,
    above_resume_since: Option<Instant>,
    video_suspended: bool,
    has_feedback: bool,
    last_drop_reason: Option<&'static str>,
    twcc_window: VecDeque<TwccSeqOutcome>,
    last_rr_at: Option<Instant>,
    last_rr_loss: f64,
}

impl Default for GccEstimator {
    fn default() -> Self {
        Self {
            est_kbps: f64::from(DEFAULT_INITIAL_BWE_KBPS),
            min_kbps: 30,
            max_kbps: DEFAULT_MAX_BWE_KBPS,
            audio_reserve_kbps: 48,
            suspend_kbps: 80,
            resume_kbps: 120,
            suspend_hold: Duration::from_secs(3),
            resume_hold: Duration::from_secs(3),
            trend_ms: 0.0,
            rtt_ms: None,
            last_dec: None,
            last_inc: None,
            below_suspend_since: None,
            above_resume_since: None,
            video_suspended: false,
            has_feedback: false,
            last_drop_reason: None,
            twcc_window: VecDeque::new(),
            last_rr_at: None,
            last_rr_loss: 0.0,
        }
    }
}

impl GccEstimator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn on_twcc(&mut self, fb: &TwccFeedback, history: &SentPacketHistory, now: Instant) {
        if fb.reports.is_empty() {
            return;
        }
        while let Some(front) = self.twcc_window.front() {
            if now.saturating_duration_since(front.reported_at) > TWCC_LOSS_WINDOW
                || self.twcc_window.len() >= TWCC_LOSS_MAX_ENTRIES
            {
                self.twcc_window.pop_front();
            } else {
                break;
            }
        }
        let reorder_grace = Duration::from_millis(self.rtt_ms.map_or(
            TWCC_REORDER_GRACE_MIN_MS,
            |rtt| (rtt * 0.5).clamp(TWCC_REORDER_GRACE_MIN_MS, TWCC_REORDER_GRACE_MAX_MS),
        ) as u64);

        for rep in &fb.reports {
            if let Some(existing) = self.twcc_window.iter_mut().rev().find(|e| e.seq == rep.seq) {
                if rep.received {
                    existing.received = true;
                    existing.in_flight_until = None;
                    existing.reported_at = now;
                }
            } else {
                if self.twcc_window.len() >= TWCC_LOSS_MAX_ENTRIES {
                    self.twcc_window.pop_front();
                }
                let in_flight_until = if !rep.received {
                    history.lookup(rep.seq).and_then(|sent| {
                        if now.saturating_duration_since(sent.sent_at) < reorder_grace {
                            Some(sent.sent_at + reorder_grace)
                        } else {
                            None
                        }
                    })
                } else {
                    None
                };
                self.twcc_window.push_back(TwccSeqOutcome {
                    seq: rep.seq,
                    reported_at: now,
                    received: rep.received,
                    in_flight_until,
                });
            }
        }

        let mut settled_total = 0usize;
        let mut settled_lost = 0usize;
        for entry in &self.twcc_window {
            if entry.received {
                settled_total += 1usize;
            } else if entry.in_flight_until.is_none_or(|until| now >= until) {
                settled_total += 1usize;
                settled_lost += 1usize;
            }
        }

        let loss_ratio = if settled_lost == 0usize {
            0.0
        } else if settled_total < TWCC_LOSS_MIN_PACKETS {
            0.05
        } else {
            let raw_loss = settled_lost as f64 / settled_total as f64;
            let rr_fresh_clean = self
                .last_rr_at
                .is_some_and(|at| now.saturating_duration_since(at) <= TWCC_RR_FRESH_WINDOW)
                && self.last_rr_loss < TWCC_RR_CLEAN_MAX_LOSS;
            if rr_fresh_clean && raw_loss <= TWCC_RR_CONTRADICTION_CEIL {
                raw_loss.min(0.08)
            } else {
                raw_loss
            }
        };

        let mut prev: Option<(Instant, i64)> = None;
        for rep in &fb.reports {
            if let (Some(recv_us), Some(sent)) = (rep.arrival_us, history.lookup(rep.seq)) {
                if let Some((prev_sent_at, prev_recv_us)) = prev {
                    let d_send_us = if sent.sent_at >= prev_sent_at {
                        sent.sent_at.saturating_duration_since(prev_sent_at).as_micros() as i64
                    } else {
                        -(prev_sent_at.saturating_duration_since(sent.sent_at).as_micros() as i64)
                    };
                    if d_send_us.abs() < 5_000 {
                        continue;
                    }
                    let d_recv_us = recv_us - prev_recv_us;
                    if d_send_us < 0 || d_send_us > 500_000 || d_recv_us < 0 {
                        prev = Some((sent.sent_at, recv_us));
                        continue;
                    }
                    let delta_ms = ((d_recv_us - d_send_us) as f64 / 1000.0).clamp(-100.0, 100.0);
                    self.trend_ms = self.trend_ms * 0.85 + delta_ms * 0.15;
                }
                prev = Some((sent.sent_at, recv_us));
            }
        }

        self.apply_signal(loss_ratio, self.trend_ms > 22.0, "bwe_overuse", now);
    }

    fn is_rtt_high(&self) -> bool {
        self.rtt_ms.is_some_and(|avg| avg >= RTT_OVERUSE_MS)
    }

    pub fn on_rr(&mut self, rr: &RrFeedback, now: Instant) {
        if let Some(rtt) = rr.rtt_ms {
            let rtt_f = f64::from(rtt);
            self.rtt_ms = Some(match self.rtt_ms {
                Some(old) => 0.75 * old + 0.25 * rtt_f,
                None => rtt_f,
            });
        }
        let loss_ratio = f64::from(rr.fraction_lost) / 256.0;
        self.last_rr_at = Some(now);
        self.last_rr_loss = loss_ratio;
        let rtt_overuse = self.is_rtt_high();
        self.apply_signal(loss_ratio, rtt_overuse, "bwe_rtt", now);
    }

    fn apply_signal(
        &mut self,
        loss_ratio: f64,
        overuse: bool,
        overuse_reason: &'static str,
        now: Instant,
    ) {
        self.has_feedback = true;
        if loss_ratio > 0.10 {
            if self
                .last_dec
                .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_millis(250))
            {
                let factor = (1.0 - 0.65 * loss_ratio).clamp(0.45, 0.90);
                self.est_kbps = (self.est_kbps * factor).max(f64::from(self.min_kbps));
                self.last_dec = Some(now);
                self.last_inc = Some(now);
                self.last_drop_reason = Some("bwe_loss");
            }
        } else if overuse {
            if self
                .last_dec
                .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_millis(250))
            {
                self.est_kbps = (self.est_kbps * 0.85).max(f64::from(self.min_kbps));
                self.last_dec = Some(now);
                self.last_inc = Some(now);
                self.last_drop_reason = Some(overuse_reason);
            }
        } else if loss_ratio < 0.02 {
            if self.is_rtt_high() {
                self.last_inc = Some(now);
            } else {
                let dt = self
                    .last_inc
                    .map_or(0.25, |t| now.saturating_duration_since(t).as_secs_f64())
                    .clamp(0.0, 2.0);
                if dt >= 0.25 {
                    self.est_kbps = ((self.est_kbps * 1.35_f64.powf(dt))
                        .max(self.est_kbps + 50.0 * dt))
                    .min(f64::from(self.max_kbps));
                    self.last_inc = Some(now);
                }
            }
        }
        self.update_suspend(now);
    }

    fn update_suspend(&mut self, now: Instant) {
        if !self.video_suspended {
            if self.est_kbps < f64::from(self.suspend_kbps) {
                let since = *self.below_suspend_since.get_or_insert(now);
                if now.saturating_duration_since(since) >= self.suspend_hold {
                    self.video_suspended = true;
                    self.above_resume_since = None;
                }
            } else {
                self.below_suspend_since = None;
            }
        } else if self.est_kbps >= f64::from(self.resume_kbps) {
            let since = *self.above_resume_since.get_or_insert(now);
            if now.saturating_duration_since(since) >= self.resume_hold {
                self.video_suspended = false;
                self.below_suspend_since = None;
            }
        } else {
            self.above_resume_since = None;
        }
    }

    pub fn estimate_kbps(&self) -> u32 {
        self.est_kbps.round() as u32
    }

    pub fn video_target_kbps(&self) -> u32 {
        if self.video_suspended {
            0
        } else {
            self.estimate_kbps().saturating_sub(self.audio_reserve_kbps)
        }
    }

    pub fn is_video_suspended(&self) -> bool {
        self.video_suspended
    }

    pub fn rtt_ms(&self) -> Option<u32> {
        self.rtt_ms.map(|v| v.round() as u32)
    }

    pub fn set_max_kbps(&mut self, max_kbps: u32) {
        self.max_kbps = max_kbps.max(self.min_kbps);
        self.est_kbps = self.est_kbps.min(f64::from(self.max_kbps));
    }

    pub fn has_feedback(&self) -> bool {
        self.has_feedback
    }

    pub fn last_drop_reason(&self) -> Option<&'static str> {
        self.last_drop_reason
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PacedPacket {
    pub is_audio: bool,
    pub bytes: Vec<u8>,
    pub enqueued_at: Instant,
}

/// Token-bucket packet pacer that always prioritizes audio over queued video.
#[derive(Debug, Default)]
pub struct PriorityPacer {
    audio_q: VecDeque<PacedPacket>,
    video_q: VecDeque<PacedPacket>,
    budget_bytes: f64,
    last_update: Option<Instant>,
}

impl PriorityPacer {
    pub fn new() -> Self {
        Self::default()
    }

    fn prune_stale_video(&mut self, now: Instant) {
        let max_age = Duration::from_millis(MAX_QUEUE_MS);
        while let Some(front) = self.video_q.front() {
            if now.saturating_duration_since(front.enqueued_at) > max_age {
                self.video_q.pop_front();
            } else {
                break;
            }
        }
    }

    pub fn enqueue_audio(&mut self, bytes: Vec<u8>, now: Instant) {
        self.audio_q.push_back(PacedPacket {
            is_audio: true,
            bytes,
            enqueued_at: now,
        });
    }

    pub fn enqueue_video(&mut self, bytes: Vec<u8>, now: Instant) {
        self.prune_stale_video(now);
        self.video_q.push_back(PacedPacket {
            is_audio: false,
            bytes,
            enqueued_at: now,
        });
    }

    pub fn refill(&mut self, now: Instant, bwe_kbps: u32) {
        let dt = match self.last_update {
            Some(prev) => now.saturating_duration_since(prev).as_secs_f64().clamp(0.0, 0.5),
            None => 0.02,
        };
        let bytes_per_sec = f64::from(bwe_kbps) * 125.0 * PACE_MULTIPLIER;
        let max_budget = if bwe_kbps == 0 {
            0.0
        } else {
            (bytes_per_sec * 0.2).max(1500.0)
        };
        self.budget_bytes = (self.budget_bytes + bytes_per_sec * dt).min(max_budget);
        self.last_update = Some(now);
    }

    pub fn pop_ready(&mut self, now: Instant, bwe_kbps: u32) -> Option<PacedPacket> {
        self.refill(now, bwe_kbps);
        self.prune_stale_video(now);

        if let Some(pkt) = self.audio_q.pop_front() {
            self.budget_bytes = (self.budget_bytes - pkt.bytes.len() as f64).max(-12_000.0);
            return Some(pkt);
        }

        if let Some(front) = self.video_q.front()
            && self.budget_bytes >= front.bytes.len() as f64
        {
            let pkt = self.video_q.pop_front()?;
            self.budget_bytes -= pkt.bytes.len() as f64;
            return Some(pkt);
        }

        None
    }

    pub fn note_audio_sent(&mut self, now: Instant, bytes: usize, bwe_kbps: u32) {
        self.refill(now, bwe_kbps);
        self.budget_bytes = (self.budget_bytes - bytes as f64).max(-12_000.0);
    }

    pub fn allow_video_send(&mut self, now: Instant, bytes: usize, bwe_kbps: u32) -> bool {
        self.refill(now, bwe_kbps);
        if self.audio_q.is_empty() && self.budget_bytes >= bytes as f64 {
            self.budget_bytes -= bytes as f64;
            true
        } else {
            false
        }
    }

    pub fn pending_video_len(&self) -> usize {
        self.video_q.len()
    }

    pub fn pending_audio_len(&self) -> usize {
        self.audio_q.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn twcc_feedback_roundtrip_matches_recorder_output() {
        let mut rec = super::super::twcc::Recorder::default();
        rec.add(65534, 256);
        rec.add(0, 260);
        rec.add(1, 600);
        rec.add(2, 610);

        let pkts = rec.build(0x1122_3344, 0x5566_7788);
        assert_eq!(pkts.len(), 1);

        let fb = parse_twcc_feedback(&pkts[0]).expect("twcc feedback parses");
        assert_eq!(fb.sender_ssrc, 0x1122_3344);
        assert_eq!(fb.media_ssrc, 0x5566_7788);
        assert_eq!(fb.base_seq, 65534);
        assert_eq!(fb.fb_pkt_count, 0);
        assert_eq!(fb.reference_time_us, 64_000);
        assert_eq!(
            fb.reports,
            vec![
                TwccPacketReport {
                    seq: 65534,
                    received: true,
                    arrival_us: Some(256 * 250),
                },
                TwccPacketReport {
                    seq: 65535,
                    received: false,
                    arrival_us: None,
                },
                TwccPacketReport {
                    seq: 0,
                    received: true,
                    arrival_us: Some(260 * 250),
                },
                TwccPacketReport {
                    seq: 1,
                    received: true,
                    arrival_us: Some(600 * 250),
                },
                TwccPacketReport {
                    seq: 2,
                    received: true,
                    arrival_us: Some(610 * 250),
                },
            ]
        );

        // Also exercise run-length encoding (>= 8 identical symbols) from Recorder.
        let mut rec_run = super::super::twcc::Recorder::default();
        for i in 0u16..10u16 {
            rec_run.add(100 + i, 512 + i64::from(i) * 4);
        }
        let run_pkts = rec_run.build(0xaaaa_bbbb, 0xcccc_dddd);
        assert_eq!(run_pkts.len(), 1);
        let run_fb = parse_twcc_feedback(&run_pkts[0]).expect("run-length twcc feedback parses");
        assert_eq!(run_fb.reports.len(), 10);
        assert_eq!(run_fb.reports[0].arrival_us, Some(512 * 250));
        assert_eq!(run_fb.reports[9].arrival_us, Some((512 + 36) * 250));
    }

    #[test]
    fn rr_feedback_extracts_loss_jitter_and_rtt() {
        let own_ssrc = 0x1234_5678u32;
        let peer_ssrc = 0x8765_4321u32;
        let lsr = 0x1000_0000u32;
        let dlsr = 0x0000_1000u32;
        let now_mid = 0x1000_2000u32;
        let cum_lost: i32 = -5;

        // Build an RTCP RR (PT=201, RC=1, length=7 words => 32 bytes).
        let mut pkt = vec![0x81, 201, 0, 7];
        pkt.extend(peer_ssrc.to_be_bytes());
        pkt.extend(own_ssrc.to_be_bytes());
        pkt.push(26); // fraction_lost (~10%)
        pkt.extend(&cum_lost.to_be_bytes()[1..4]);
        pkt.extend(42u32.to_be_bytes()); // ext_high
        pkt.extend(321u32.to_be_bytes()); // jitter
        pkt.extend(lsr.to_be_bytes());
        pkt.extend(dlsr.to_be_bytes());

        let rr = parse_rr_feedback(&pkt, own_ssrc, now_mid).expect("rr block parses");
        assert_eq!(rr.fraction_lost, 26);
        assert_eq!(rr.cum_lost, -5);
        assert_eq!(rr.jitter, 321);
        assert_eq!(rr.lsr, lsr);
        assert_eq!(rr.dlsr, dlsr);
        assert_eq!(rr.rtt_ms, Some(62));
        assert_ne!(current_ntp_mid(), 0);
    }

    #[test]
    fn gcc_drops_on_loss_and_overuse_recovers_when_clean_and_suspends_video() {
        let mut gcc = GccEstimator::new();
        let mut history = SentPacketHistory::new();
        let t0 = Instant::now();

        assert_eq!(gcc.estimate_kbps(), DEFAULT_INITIAL_BWE_KBPS);
        assert!(!gcc.has_feedback());
        assert!(!gcc.is_video_suspended());
        assert_eq!(gcc.video_target_kbps(), DEFAULT_INITIAL_BWE_KBPS - 48u32);

        // 1. Drop on high loss (>10%) via RR.
        let rr_loss = RrFeedback {
            fraction_lost: 64,
            cum_lost: 10,
            jitter: 20,
            lsr: 100,
            dlsr: 10,
            rtt_ms: Some(40),
        };
        gcc.on_rr(&rr_loss, t0);
        assert!(gcc.has_feedback());
        assert_eq!(gcc.rtt_ms(), Some(40));
        let after_loss = gcc.estimate_kbps();
        assert!(after_loss < DEFAULT_INITIAL_BWE_KBPS);

        // 2. Drop on overuse via TWCC inter-arrival delay trend (>22ms).
        let mut t = t0 + Duration::from_millis(300);
        for step in 0..8u16 {
            let seq = 10 + step;
            let sent_at = t + Duration::from_millis(u64::from(step) * 20);
            history.record(seq, sent_at, 1200, true);
        }
        let overuse_fb = TwccFeedback {
            sender_ssrc: 1,
            media_ssrc: 2,
            base_seq: 10,
            fb_pkt_count: 0,
            reference_time_us: 0,
            reports: (0..8u16)
                .map(|i| TwccPacketReport {
                    seq: 10 + i,
                    received: true,
                    // 20ms send spacing, 60ms recv spacing => +40ms delta per packet.
                    arrival_us: Some(i64::from(i) * 60_000),
                })
                .collect(),
        };
        gcc.on_twcc(&overuse_fb, &history, t);
        let after_overuse = gcc.estimate_kbps();
        assert!(after_overuse < after_loss);

        // 3. Drive below suspend_kbps (80) and hold for 3s to trigger video suspension.
        for k in 1..=20u64 {
            t = t0 + Duration::from_millis(300 + k * 300);
            gcc.on_rr(
                &RrFeedback {
                    fraction_lost: 128,
                    cum_lost: 50,
                    jitter: 30,
                    lsr: 0,
                    dlsr: 0,
                    rtt_ms: None,
                },
                t,
            );
        }
        assert!(gcc.estimate_kbps() < 80);
        assert!(gcc.is_video_suspended());
        assert_eq!(gcc.video_target_kbps(), 0);

        // 4. Clean feedback recovers estimate and resumes video after >= 3s above 120 kbps.
        let mut seq_base = 100u16;
        for _ in 0..40 {
            t += Duration::from_millis(300);
            let s0 = seq_base;
            let s1 = seq_base + 1;
            seq_base += 2;
            history.record(s0, t, 1200, true);
            history.record(s1, t + Duration::from_millis(20), 1200, true);
            let clean_fb = TwccFeedback {
                sender_ssrc: 1,
                media_ssrc: 2,
                base_seq: s0,
                fb_pkt_count: 1,
                reference_time_us: 0,
                reports: vec![
                    TwccPacketReport {
                        seq: s0,
                        received: true,
                        arrival_us: Some(100_000),
                    },
                    TwccPacketReport {
                        seq: s1,
                        received: true,
                        arrival_us: Some(120_000),
                    },
                ],
            };
            gcc.on_twcc(&clean_fb, &history, t);
        }
        assert!(gcc.estimate_kbps() >= 120);
        assert!(!gcc.is_video_suspended());
        assert!(gcc.video_target_kbps() > 0);
    }

    #[test]
    fn priority_pacer_always_sends_audio_before_queued_video_and_drops_stale() {
        let mut pacer = PriorityPacer::new();
        let t0 = Instant::now();

        // Deplete budget below zero via direct audio send.
        pacer.note_audio_sent(t0, 4000, 300);
        assert!(!pacer.allow_video_send(t0, 1200, 300));

        // Enqueue video first, then audio.
        pacer.enqueue_video(vec![0xAA; 1200], t0);
        pacer.enqueue_audio(vec![0x11; 160], t0);
        assert_eq!(pacer.pending_video_len(), 1);
        assert_eq!(pacer.pending_audio_len(), 1);

        // Audio must always pop first regardless of negative budget.
        let popped = pacer.pop_ready(t0, 300).expect("audio pops immediately");
        assert!(popped.is_audio);
        assert_eq!(popped.bytes.len(), 160);

        // Video still blocked at t0 because budget is negative.
        assert!(pacer.pop_ready(t0, 300).is_none());
        assert_eq!(pacer.pending_video_len(), 1);

        // Advance past MAX_QUEUE_MS (2000ms): stale video is dropped on enqueue/pop.
        let t_late = t0 + Duration::from_millis(MAX_QUEUE_MS + 100);
        pacer.enqueue_video(vec![0xBB; 800], t_late);
        assert_eq!(pacer.pending_video_len(), 1);

        let fresh = pacer
            .pop_ready(t_late + Duration::from_millis(100), 300)
            .expect("fresh video pops once budget refills");
        assert!(!fresh.is_audio);
        assert_eq!(fresh.bytes, vec![0xBB; 800]);
    }

    #[test]
    fn gcc_ignores_intraburst_pairs_and_mild_15ms_jitter_without_collapsing() {
        let mut gcc = GccEstimator::new();
        let mut history = SentPacketHistory::new();
        let mut t = Instant::now();

        // 1. Intra-burst 1ms pairs with large arrival gaps must be ignored (<5ms send spacing).
        for i in 0..8u16 {
            history.record(i, t + Duration::from_millis(u64::from(i)), 1200, true);
        }
        let burst_fb = TwccFeedback {
            sender_ssrc: 1,
            media_ssrc: 2,
            base_seq: 0,
            fb_pkt_count: 0,
            reference_time_us: 0,
            reports: (0..8u16)
                .map(|i| TwccPacketReport {
                    seq: i,
                    received: true,
                    arrival_us: Some(i64::from(i) * 25_000),
                })
                .collect(),
        };
        gcc.on_twcc(&burst_fb, &history, t);
        assert!(gcc.estimate_kbps() >= DEFAULT_INITIAL_BWE_KBPS);

        // 2. Mild 15ms jitter over 20ms-spaced frames must stay below the 22ms overuse threshold.
        let mut seq = 20u16;
        for step in 0..10u16 {
            t += Duration::from_millis(300);
            let mut reports = Vec::new();
            for j in 0..4u16 {
                let s = seq + j;
                history.record(s, t + Duration::from_millis(u64::from(j) * 20), 1200, true);
                reports.push(TwccPacketReport {
                    seq: s,
                    received: true,
                    // 20ms send spacing, 35ms recv spacing => +15ms mild jitter.
                    arrival_us: Some(i64::from(step) * 200_000 + i64::from(j) * 35_000),
                });
            }
            seq += 4;
            let jitter_fb = TwccFeedback {
                sender_ssrc: 1,
                media_ssrc: 2,
                base_seq: seq - 4,
                fb_pkt_count: step as u8,
                reference_time_us: 0,
                reports,
            };
            gcc.on_twcc(&jitter_fb, &history, t);
        }
        assert!(gcc.estimate_kbps() >= DEFAULT_INITIAL_BWE_KBPS);
        assert!(!gcc.is_video_suspended());
    }

    #[test]
    fn gcc_starts_high_drops_fast_on_loss_and_recovers_multiplicatively() {
        let mut gcc = GccEstimator::new();
        let t0 = Instant::now();

        assert_eq!(gcc.estimate_kbps(), DEFAULT_INITIAL_BWE_KBPS);
        assert_eq!(gcc.video_target_kbps(), DEFAULT_INITIAL_BWE_KBPS - 48u32);

        for step in 0..3u64 {
            let now = t0 + Duration::from_millis(step * 300);
            gcc.on_rr(
                &RrFeedback {
                    fraction_lost: 128,
                    cum_lost: 10,
                    jitter: 0,
                    lsr: 0,
                    dlsr: 0,
                    rtt_ms: None,
                },
                now,
            );
        }
        assert!(gcc.estimate_kbps() <= 500u32);
        assert_eq!(gcc.last_drop_reason(), Some("bwe_loss"));

        for step in 0..18u64 {
            let now = t0 + Duration::from_millis(850 + step * 250);
            gcc.on_rr(
                &RrFeedback {
                    fraction_lost: 0,
                    cum_lost: 10,
                    jitter: 0,
                    lsr: 0,
                    dlsr: 0,
                    rtt_ms: None,
                },
                now,
            );
        }
        assert!(gcc.video_target_kbps() >= 1400u32);
    }

    #[test]
    fn gcc_drops_on_sustained_high_rtt_recovers_to_2500_video_and_clamps_max() {
        let mut gcc = GccEstimator::new();
        let t0 = Instant::now();

        for step in 0..3u64 {
            let now = t0 + Duration::from_millis(step * 300);
            gcc.on_rr(
                &RrFeedback {
                    fraction_lost: 0,
                    cum_lost: 0,
                    jitter: 0,
                    lsr: 0,
                    dlsr: 0,
                    rtt_ms: Some(350),
                },
                now,
            );
        }
        assert!(gcc.estimate_kbps() < DEFAULT_INITIAL_BWE_KBPS);
        assert_eq!(gcc.last_drop_reason(), Some("bwe_rtt"));

        for step in 0..25u64 {
            let now = t0 + Duration::from_millis(850 + step * 250);
            gcc.on_rr(
                &RrFeedback {
                    fraction_lost: 0,
                    cum_lost: 0,
                    jitter: 0,
                    lsr: 0,
                    dlsr: 0,
                    rtt_ms: Some(40),
                },
                now,
            );
        }
        assert_eq!(gcc.estimate_kbps(), DEFAULT_MAX_BWE_KBPS);
        assert_eq!(gcc.video_target_kbps(), 2500u32);

        gcc.set_max_kbps(1200u32);
        assert_eq!(gcc.estimate_kbps(), 1200u32);
        assert_eq!(gcc.video_target_kbps(), 1200u32 - 48u32);
    }

    #[test]
    fn gcc_clean_twcc_does_not_raise_bwe_while_rr_rtt_is_high() {
        let mut gcc = GccEstimator::new();
        let mut history = SentPacketHistory::new();
        let t0 = Instant::now();

        let send_clean_twcc = |gcc: &mut GccEstimator,
                               history: &mut SentPacketHistory,
                               base_seq: u16,
                               fb_pkt_count: u8,
                               now: Instant| {
            let s0 = base_seq;
            let s1 = base_seq + 1;
            history.record(s0, now, 1200, true);
            history.record(s1, now + Duration::from_millis(20), 1200, true);
            let clean_fb = TwccFeedback {
                sender_ssrc: 1,
                media_ssrc: 2,
                base_seq: s0,
                fb_pkt_count,
                reference_time_us: 0,
                reports: vec![
                    TwccPacketReport {
                        seq: s0,
                        received: true,
                        arrival_us: Some(100_000),
                    },
                    TwccPacketReport {
                        seq: s1,
                        received: true,
                        arrival_us: Some(120_000),
                    },
                ],
            };
            gcc.on_twcc(&clean_fb, history, now);
        };

        gcc.on_rr(
            &RrFeedback {
                fraction_lost: 0,
                cum_lost: 0,
                jitter: 0,
                lsr: 0,
                dlsr: 0,
                rtt_ms: Some(350),
            },
            t0,
        );
        let after_rr = gcc.estimate_kbps();
        assert!(after_rr < DEFAULT_INITIAL_BWE_KBPS);
        assert_eq!(gcc.last_drop_reason(), Some("bwe_rtt"));

        for step in 0..3u64 {
            let now = t0 + Duration::from_millis(250 * (step + 1));
            send_clean_twcc(
                &mut gcc,
                &mut history,
                10 + (step as u16) * 2,
                step as u8,
                now,
            );
            assert!(gcc.estimate_kbps() <= after_rr);
            assert_eq!(gcc.estimate_kbps(), after_rr);
        }

        gcc.on_rr(
            &RrFeedback {
                fraction_lost: 0,
                cum_lost: 0,
                jitter: 0,
                lsr: 0,
                dlsr: 0,
                rtt_ms: Some(350),
            },
            t0 + Duration::from_millis(1000),
        );
        let after_rr2 = gcc.estimate_kbps();
        assert!(after_rr2 < after_rr);

        gcc.on_rr(
            &RrFeedback {
                fraction_lost: 0,
                cum_lost: 0,
                jitter: 0,
                lsr: 0,
                dlsr: 0,
                rtt_ms: Some(40),
            },
            t0 + Duration::from_millis(1250),
        );
        send_clean_twcc(
            &mut gcc,
            &mut history,
            20,
            3,
            t0 + Duration::from_millis(1500),
        );
        assert!(gcc.estimate_kbps() > after_rr2);
    }

    #[test]
    fn gcc_twcc_small_feedbacks_and_nack_reordering_with_rr_zero_do_not_drop() {
        let mut gcc = GccEstimator::new();
        let mut history = SentPacketHistory::new();
        let t0 = Instant::now();
        let mut next_seq = 1u16;
        let mut delayed_pkt: Option<(u16, Instant)> = None;

        for step in 0u64..1200u64 {
            let fb_base = t0 + Duration::from_millis(step * 50u64);
            let now = fb_base + Duration::from_millis(45u64);
            if step % 20u64 == 0u64 {
                gcc.on_rr(
                    &RrFeedback {
                        fraction_lost: 0,
                        cum_lost: 0,
                        jitter: 500,
                        lsr: 0,
                        dlsr: 0,
                        rtt_ms: Some(50),
                    },
                    now,
                );
            }

            let count = if step % 10u64 == 5u64 {
                6u16
            } else {
                7u16 + (step % 2u64) as u16
            };
            let mut reports = Vec::with_capacity(usize::from(count) + 1usize);
            if let Some((dseq, dsent)) = delayed_pkt.take() {
                let recv_us = dsent.saturating_duration_since(t0).as_micros() as i64 + 25_000i64;
                reports.push(TwccPacketReport {
                    seq: dseq,
                    received: true,
                    arrival_us: Some(recv_us),
                });
            }

            for j in 0u16..count {
                let seq = next_seq;
                next_seq = next_seq.wrapping_add(1u16);
                let sent_at = fb_base + Duration::from_millis(u64::from(j) * 6u64);
                history.record(seq, sent_at, 1200, true);

                let perm_loss = j == 0u16 && step % 10u64 == 5u64;
                let reordered = j == count - 1u16 && step % 4u64 == 2u64 && delayed_pkt.is_none();
                if perm_loss {
                    reports.push(TwccPacketReport {
                        seq,
                        received: false,
                        arrival_us: None,
                    });
                } else if reordered {
                    delayed_pkt = Some((seq, sent_at));
                    reports.push(TwccPacketReport {
                        seq,
                        received: false,
                        arrival_us: None,
                    });
                } else {
                    let recv_us =
                        sent_at.saturating_duration_since(t0).as_micros() as i64 + 25_000i64;
                    reports.push(TwccPacketReport {
                        seq,
                        received: true,
                        arrival_us: Some(recv_us),
                    });
                }
            }

            let fb = TwccFeedback {
                sender_ssrc: 1,
                media_ssrc: 2,
                base_seq: reports[0].seq,
                fb_pkt_count: step as u8,
                reference_time_us: 0,
                reports,
            };
            gcc.on_twcc(&fb, &history, now);
        }

        assert!(gcc.estimate_kbps() >= DEFAULT_INITIAL_BWE_KBPS);
        assert_eq!(gcc.last_drop_reason(), None);
        assert!(!gcc.is_video_suspended());
    }

    #[test]
    fn gcc_twcc_inflight_packets_recovered_within_reorder_grace_are_not_lost() {
        let mut gcc = GccEstimator::new();
        let mut history = SentPacketHistory::new();
        let t0 = Instant::now();

        // Establish 20 settled received packets so TWCC_LOSS_MIN_PACKETS is satisfied.
        let mut base_reports = Vec::with_capacity(20usize);
        for i in 0u16..20u16 {
            let seq = 1u16 + i;
            let sent_at = t0 + Duration::from_millis(u64::from(i) * 5u64);
            history.record(seq, sent_at, 1200, true);
            base_reports.push(TwccPacketReport {
                seq,
                received: true,
                arrival_us: Some(i64::from(i) * 5_000i64),
            });
        }
        gcc.on_twcc(
            &TwccFeedback {
                sender_ssrc: 1,
                media_ssrc: 2,
                base_seq: 1,
                fb_pkt_count: 0,
                reference_time_us: 0,
                reports: base_reports,
            },
            &history,
            t0 + Duration::from_millis(100u64),
        );

        // 4 newly sent packets (5..20ms old at t1 < 80ms reorder grace) reported missing in TWCC #1.
        let t1 = t0 + Duration::from_millis(120u64);
        let mut missing_reports = Vec::with_capacity(4usize);
        for k in 0u16..4u16 {
            let seq = 21u16 + k;
            let sent_at = t0 + Duration::from_millis(100u64 + u64::from(k) * 5u64);
            history.record(seq, sent_at, 1200, true);
            missing_reports.push(TwccPacketReport {
                seq,
                received: false,
                arrival_us: None,
            });
        }
        gcc.on_twcc(
            &TwccFeedback {
                sender_ssrc: 1,
                media_ssrc: 2,
                base_seq: 21,
                fb_pkt_count: 1,
                reference_time_us: 0,
                reports: missing_reports,
            },
            &history,
            t1,
        );
        assert!(gcc.estimate_kbps() >= DEFAULT_INITIAL_BWE_KBPS);
        assert_eq!(gcc.last_drop_reason(), None);

        // All 4 packets arrive in TWCC #2 (40ms later, still within the 80ms reorder grace).
        let t2 = t1 + Duration::from_millis(40u64);
        let recovered_reports: Vec<TwccPacketReport> = (0u16..4u16)
            .map(|k| TwccPacketReport {
                seq: 21u16 + k,
                received: true,
                arrival_us: Some(100_000i64 + i64::from(k) * 5_000i64),
            })
            .collect();
        gcc.on_twcc(
            &TwccFeedback {
                sender_ssrc: 1,
                media_ssrc: 2,
                base_seq: 21,
                fb_pkt_count: 2,
                reference_time_us: 0,
                reports: recovered_reports,
            },
            &history,
            t2,
        );

        // Advance past reorder grace (t0 + 250ms) to confirm recovered packets never settle as lost.
        let t3 = t0 + Duration::from_millis(250u64);
        history.record(25u16, t0 + Duration::from_millis(240u64), 1200, true);
        gcc.on_twcc(
            &TwccFeedback {
                sender_ssrc: 1,
                media_ssrc: 2,
                base_seq: 25,
                fb_pkt_count: 3,
                reference_time_us: 0,
                reports: vec![TwccPacketReport {
                    seq: 25,
                    received: true,
                    arrival_us: Some(240_000i64),
                }],
            },
            &history,
            t3,
        );
        assert!(gcc.estimate_kbps() >= DEFAULT_INITIAL_BWE_KBPS);
        assert_eq!(gcc.last_drop_reason(), None);
    }

    #[test]
    fn gcc_twcc_severe_sustained_loss_still_cuts_bwe_even_after_clean_rr() {
        let mut gcc = GccEstimator::new();
        let history = SentPacketHistory::new();
        let t0 = Instant::now();
        let mut next_seq = 1u16;

        for step in 0u64..25u64 {
            let now = t0 + Duration::from_millis(step * 300u64);
            if step % 4u64 == 0u64 {
                gcc.on_rr(
                    &RrFeedback {
                        fraction_lost: 0,
                        cum_lost: 0,
                        jitter: 20,
                        lsr: 0,
                        dlsr: 0,
                        rtt_ms: Some(50),
                    },
                    now,
                );
            }
            let base_seq = next_seq;
            let reports: Vec<TwccPacketReport> = (0u16..10u16)
                .map(|j| {
                    let seq = next_seq;
                    next_seq = next_seq.wrapping_add(1u16);
                    let received = j == 0u16 || j == 9u16;
                    TwccPacketReport {
                        seq,
                        received,
                        arrival_us: if received {
                            Some(i64::from(j) * 5_000i64)
                        } else {
                            None
                        },
                    }
                })
                .collect();
            gcc.on_twcc(
                &TwccFeedback {
                    sender_ssrc: 1,
                    media_ssrc: 2,
                    base_seq,
                    fb_pkt_count: step as u8,
                    reference_time_us: 0,
                    reports,
                },
                &history,
                now,
            );
        }

        assert_eq!(gcc.last_drop_reason(), Some("bwe_loss"));
        assert!(gcc.estimate_kbps() < 80u32);
        assert!(gcc.is_video_suspended());
        assert_eq!(gcc.video_target_kbps(), 0u32);
    }
}
