// Phát tiếng cuộc gọi ĐỘ TRỄ THẤP (như Tele Rust): đọc luồng WAV bằng fetch + Web Audio, xếp lịch từng khối ~60 ms và BỎ khối khi hàng đợi
// dài quá 350 ms. Thẻ <audio> đệm luồng HTTP 1–3 s ⇒ «tiếng chậm như loa Google»; Web Audio thì không.
(function (root, factory) {
  const api = factory();
  if (typeof module === "object" && module.exports) module.exports = api;
  else root.LowLat = api;
})(typeof window === "undefined" ? globalThis : window, function () {
  const LEAD = 0.06, MIN_TARGET = 0.06, MAX_TARGET = 0.12, MAX_QUEUE = 0.35;
  const MAX_CHUNK_SEC = 0.06;
  const UNDERRUN_STEP = 0.02, STABLE_DECAY_CHUNKS = 150, STABLE_DECAY_STEP = 0.005, MAX_PLC_FRAMES = 4;

  function driftRate(avgLead, targetLead) {
    if (!Number.isFinite(avgLead)) return 1.0;
    const target = Number.isFinite(targetLead) ? targetLead : LEAD;
    if (Math.abs(avgLead - target) <= 0.025 + 1e-9) return 1.0;
    const raw = 1 + (avgLead - target) * 0.25;
    return Math.max(0.96, Math.min(1.04, raw));
  }

  function wavInfo(head) {
    if (head.length < 44 || String.fromCharCode(head[0], head[1], head[2], head[3]) !== "RIFF") return null;
    const v = new DataView(head.buffer, head.byteOffset, head.byteLength);
    return { channels: v.getUint16(22, true) || 1, rate: v.getUint32(24, true) || 16000, dataAt: 44 };
  }

  function ensureOutState(out) {
    if (typeof out.underruns !== "number") out.underruns = 0;
    if (typeof out.dropped !== "number") out.dropped = 0;
    if (typeof out.avgLead !== "number") out.avgLead = LEAD;
    if (typeof out.rate !== "number") out.rate = 1.0;
    if (typeof out.targetLead !== "number") out.targetLead = LEAD;
    if (typeof out.stableChunks !== "number") out.stableChunks = 0;
    if (typeof out.silenceMs !== "number") out.silenceMs = 0;
    if (typeof out.plcMs !== "number") out.plcMs = 0;
    if (typeof out.plcStreak !== "number") out.plcStreak = 0;
    if (typeof out.plcActive !== "boolean") out.plcActive = false;
    if (typeof out.hasVoice !== "boolean") out.hasVoice = false;
    if (!("lastTail" in out)) out.lastTail = null;
  }

  function synthesizePlc(out, info) {
    if (!out || !out.ctx || !info || !out.lastTail || !out.lastTail.length || !out.hasVoice) return false;
    ensureOutState(out);
    if (out.plcStreak >= MAX_PLC_FRAMES) return false;
    const ctx = out.ctx;
    const rate = info.rate || 16000;
    const channels = Math.max(1, info.channels || out.lastTail.length || 1);
    const frames = Math.max(1, Math.round(rate * 0.02));
    const buffer = ctx.createBuffer(channels, frames, rate);
    const streak = out.plcStreak;
    const g0 = Math.pow(0.55, streak);
    const g1 = Math.pow(0.55, streak + 1);
    for (let ch = 0; ch < channels; ch++) {
      const tail = out.lastTail[ch] || out.lastTail[0];
      const data = buffer.getChannelData(ch);
      const tLen = tail ? tail.length : 0;
      if (!tLen) continue;
      for (let i = 0; i < frames; i++) {
        const gain = g0 + ((g1 - g0) * i) / frames;
        const srcIdx = tLen - 1 - (i % tLen);
        data[i] = tail[srcIdx] * gain;
      }
    }
    const node = ctx.createBufferSource();
    node.buffer = buffer;
    node.connect(ctx.destination);
    const startAt = Math.max(out.next, ctx.currentTime + 0.004);
    if (startAt > out.next && (out.scheduled > 0 || out.next > 0)) {
      out.silenceMs += Math.round((startAt - out.next) * 1000);
    }
    node.start(startAt);
    out.next = startAt + buffer.duration;
    out.plcStreak = streak + 1;
    out.plcMs += 20;
    out.plcActive = true;
    return true;
  }

  function schedulePcmSlice(out, bytes, info) {
    const ctx = out.ctx, frameBytes = 2 * info.channels, frames = Math.floor(bytes.length / frameBytes);
    if (!frames) return;
    ensureOutState(out);
    const now = ctx.currentTime;
    const rawLead = out.next - now;
    const sampleRate = info.rate || 16000;
    const chunkDur = frames / sampleRate;
    let needFadeIn = false;
    if (out.next < now + 0.02) {
      const prevNext = out.next;
      const hadAudio = out.scheduled > 0 || out.next > 0;
      if (hadAudio) {
        out.underruns++;
        out.targetLead = Math.min(MAX_TARGET, +(out.targetLead + UNDERRUN_STEP).toFixed(4));
        out.stableChunks = 0;
        needFadeIn = true;
      }
      const nextStart = now + out.targetLead;
      if (hadAudio) {
        out.silenceMs += Math.max(0, Math.round((nextStart - prevNext) * 1000));
      }
      out.next = nextStart;                         // hết hàng đợi: bắt đầu lại với độ trễ thích nghi
    } else if (out.next + chunkDur > now + MAX_QUEUE + 1e-9) {
      out.dropped++;
      out.avgLead = out.avgLead * 0.8 + rawLead * 0.2;
      out.rate = driftRate(out.avgLead, out.targetLead);
      return;                                                  // trễ dồn lên: bỏ khối này để bắt kịp
    } else if (out.scheduled > 0) {
      out.stableChunks++;
      if (out.stableChunks >= STABLE_DECAY_CHUNKS) {
        out.targetLead = Math.max(MIN_TARGET, +(out.targetLead - STABLE_DECAY_STEP).toFixed(4));
        out.stableChunks = 0;
      }
    }
    const curLead = out.next - now;
    out.avgLead = out.scheduled === 0 ? curLead : (out.avgLead * 0.8 + curLead * 0.2);
    const rate = driftRate(out.avgLead, out.targetLead);
    out.rate = rate;
    const buffer = ctx.createBuffer(info.channels, frames, info.rate);
    const view = new DataView(bytes.buffer, bytes.byteOffset, frames * frameBytes);
    const fade = (needFadeIn || out.plcActive) ? Math.min(frames, Math.round((info.rate || 16000) * 0.005)) : 0;
    const tailLen = Math.min(frames, Math.max(1, Math.round((info.rate || 16000) * 0.02)));
    const tail = [];
    let hasVoice = false;
    for (let ch = 0; ch < info.channels; ch++) {
      const data = buffer.getChannelData(ch);
      for (let i = 0; i < frames; i++) {
        let s = view.getInt16((i * info.channels + ch) * 2, true) / 32768;
        if (fade > 0 && i < fade) s *= i / fade;
        if (!hasVoice && (s > 0.0005 || s < -0.0005)) hasVoice = true;
        data[i] = s;
      }
      tail.push(data.slice(frames - tailLen));
    }
    out.lastTail = tail;
    out.hasVoice = hasVoice;
    out.plcStreak = 0;
    out.plcActive = false;
    const node = ctx.createBufferSource(); node.buffer = buffer;
    if (node.playbackRate && typeof node.playbackRate === "object" && "value" in node.playbackRate) {
      node.playbackRate.value = rate;
    }
    node.connect(ctx.destination);
    node.start(out.next); out.next += buffer.duration / rate;
    out.scheduled++;
  }

  function schedulePcm(out, bytes, info) {
    if (!bytes || !info) return;
    const frameBytes = 2 * info.channels;
    const totalFrames = Math.floor(bytes.length / frameBytes);
    if (!totalFrames) return;
    const maxChunkFrames = Math.max(1, Math.round((info.rate || 16000) * MAX_CHUNK_SEC));
    const maxChunkBytes = maxChunkFrames * frameBytes;
    const totalBytes = totalFrames * frameBytes;
    if (totalBytes <= maxChunkBytes) {
      schedulePcmSlice(out, bytes.subarray(0, totalBytes), info);
      return;
    }
    for (let off = 0; off < totalBytes; off += maxChunkBytes) {
      schedulePcmSlice(out, bytes.subarray(off, Math.min(off + maxChunkBytes, totalBytes)), info);
    }
  }

  function getStats(out) {
    const bufMs = out && out.ctx ? Math.max(0, Math.round((out.next - out.ctx.currentTime) * 1000)) : 0;
    const targetMs = Math.round(((out && out.targetLead) || LEAD) * 1000);
    const rateMilli = Math.round(((out && out.rate) || 1.0) * 1000);
    return {
      bufMs,
      targetMs,
      underruns: (out && out.underruns) || 0,
      silenceMs: (out && out.silenceMs) || 0,
      plcMs: (out && out.plcMs) || 0,
      dropped: (out && out.dropped) || 0,
      rateMilli,
      scheduled: (out && out.scheduled) || 0,
    };
  }

  function supported() { return typeof window !== "undefined" && !!(window.AudioContext || window.webkitAudioContext) && typeof ReadableStream !== "undefined" && typeof fetch === "function"; }

  /** Bắt đầu phát `url` (luồng WAV). hooks.onState("running"|"suspended"), hooks.onError(err), hooks.onEnd(). Trả điều khiển {stop(), ctx, out}. */
  function output(url, hooks) {
    hooks = hooks || {};
    const Ctx = window.AudioContext || window.webkitAudioContext;
    const ctx = new Ctx({ latencyHint: "interactive" }), controller = new AbortController();
    const out = {
      ctx, next: 0, scheduled: 0, stopped: false,
      avgLead: LEAD, rate: 1.0, underruns: 0, dropped: 0,
      targetLead: LEAD, stableChunks: 0, silenceMs: 0,
      plcMs: 0, plcStreak: 0, plcActive: false, hasVoice: false, lastTail: null,
    };
    let info = null;
    if (hooks.sinkId && typeof ctx.setSinkId === "function") ctx.setSinkId(hooks.sinkId).catch(() => {});   // loa đã chọn; không hỗ trợ/đã rút ⇒ dùng loa mặc định
    const notifyState = () => { if (hooks.onState) hooks.onState(ctx.state); };
    const state = () => {
      if (!out.stopped && (ctx.state === "suspended" || ctx.state === "interrupted")) {
        try { const rp = ctx.resume(); if (rp && rp.catch) rp.catch(() => {}); } catch (e) { /* ignore */ }
      }
      notifyState();
    };
    ctx.onstatechange = state; ctx.resume().then(notifyState, notifyState);
    let plcTimer = typeof setInterval === "function" ? setInterval(() => {
      if (!out.stopped && info && out.scheduled > 0 && ctx.state === "running" && (out.next - ctx.currentTime) < 0.015 && out.plcStreak < MAX_PLC_FRAMES) {
        synthesizePlc(out, info);
      }
    }, 20) : 0;
    const clearPlcTimer = () => {
      if (plcTimer && typeof clearInterval === "function") {
        clearInterval(plcTimer);
        plcTimer = 0;
      }
    };
    (async () => {
      let streamEndedNormally = false;
      try {
        const response = await fetch(url, { credentials: "same-origin", signal: controller.signal });
        if (!response.ok || !response.body) {
          const err = new Error("Luồng âm thanh lỗi " + response.status);
          err.status = response.status;
          throw err;
        }
        const reader = response.body.getReader();
        let head = new Uint8Array(0), rest = new Uint8Array(0);
        for (;;) {
          const { value, done } = await reader.read();
          if (done || out.stopped) {
            if (done && !out.stopped) streamEndedNormally = true;
            break;
          }
          let chunk = value;
          if (!info) {
            const joined = new Uint8Array(head.length + chunk.length); joined.set(head); joined.set(chunk, head.length);
            if (joined.length < 44) { head = joined; continue; }
            info = wavInfo(joined) || { channels: 1, rate: 16000, dataAt: 0 };
            chunk = joined.subarray(info.dataAt);
          }
          const merged = new Uint8Array(rest.length + chunk.length); merged.set(rest); merged.set(chunk, rest.length);
          const usable = merged.length - (merged.length % (2 * info.channels));
          schedulePcm(out, merged.subarray(0, usable), info);
          rest = merged.slice(usable);
        }
      } catch (e) {
        if (!out.stopped && e.name !== "AbortError" && hooks.onError) hooks.onError(e);
      } finally {
        clearPlcTimer();
      }
      if (streamEndedNormally && !out.stopped && hooks.onEnd) hooks.onEnd();
    })();
    return {
      out, ctx,
      resume() { return ctx.resume().then(notifyState, notifyState); },
      stop() {
        out.stopped = true;
        clearPlcTimer();
        try { controller.abort(); ctx.close().catch(() => {}); } catch (e) { /* đã đóng */ }
      },
    };
  }

  return { supported, output, schedulePcm, synthesizePlc, getStats, wavInfo, driftRate, LEAD, MIN_TARGET, MAX_TARGET, MAX_QUEUE };
});
