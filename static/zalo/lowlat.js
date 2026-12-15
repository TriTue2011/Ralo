// Phát tiếng cuộc gọi ĐỘ TRỄ THẤP (như Tele Rust): đọc luồng WAV bằng fetch + Web Audio, xếp lịch từng khối ~60 ms và BỎ khối khi hàng đợi
// dài quá 350 ms. Thẻ <audio> đệm luồng HTTP 1–3 s ⇒ «tiếng chậm như loa Google»; Web Audio thì không.
(function (root, factory) {
  const api = factory();
  if (typeof module === "object" && module.exports) module.exports = api;
  else root.LowLat = api;
})(typeof window === "undefined" ? globalThis : window, function () {
  const LEAD = 0.06, MAX_QUEUE = 0.35;

  function driftRate(avgLead) {
    if (!Number.isFinite(avgLead)) return 1.0;
    if (avgLead >= 0.035 && avgLead <= 0.085) return 1.0;
    const raw = 1 + (avgLead - LEAD) * 0.25;
    return Math.max(0.96, Math.min(1.04, raw));
  }

  function wavInfo(head) {
    if (head.length < 44 || String.fromCharCode(head[0], head[1], head[2], head[3]) !== "RIFF") return null;
    const v = new DataView(head.buffer, head.byteOffset, head.byteLength);
    return { channels: v.getUint16(22, true) || 1, rate: v.getUint32(24, true) || 16000, dataAt: 44 };
  }

  function schedulePcm(out, bytes, info) {
    const ctx = out.ctx, frameBytes = 2 * info.channels, frames = Math.floor(bytes.length / frameBytes);
    if (!frames) return;
    if (typeof out.underruns !== "number") out.underruns = 0;
    if (typeof out.dropped !== "number") out.dropped = 0;
    if (typeof out.avgLead !== "number") out.avgLead = LEAD;
    if (typeof out.rate !== "number") out.rate = 1.0;
    const now = ctx.currentTime;
    const rawLead = out.next - now;
    if (out.next < now + 0.02) {
      if (out.scheduled > 0 || out.next > 0) out.underruns++;
      out.next = now + LEAD;                                   // hết hàng đợi: bắt đầu lại với độ trễ nhỏ
    } else if (out.next > now + MAX_QUEUE) {
      out.dropped++;
      out.avgLead = out.avgLead * 0.8 + rawLead * 0.2;
      out.rate = driftRate(out.avgLead);
      return;                                                  // trễ dồn lên: bỏ khối này để bắt kịp
    }
    const curLead = out.next - now;
    out.avgLead = out.scheduled === 0 ? curLead : (out.avgLead * 0.8 + curLead * 0.2);
    const rate = driftRate(out.avgLead);
    out.rate = rate;
    const buffer = ctx.createBuffer(info.channels, frames, info.rate);
    const view = new DataView(bytes.buffer, bytes.byteOffset, frames * frameBytes);
    for (let ch = 0; ch < info.channels; ch++) {
      const data = buffer.getChannelData(ch);
      for (let i = 0; i < frames; i++) data[i] = view.getInt16((i * info.channels + ch) * 2, true) / 32768;
    }
    const node = ctx.createBufferSource(); node.buffer = buffer;
    if (node.playbackRate && typeof node.playbackRate === "object" && "value" in node.playbackRate) {
      node.playbackRate.value = rate;
    }
    node.connect(ctx.destination);
    node.start(out.next); out.next += buffer.duration / rate;
    out.scheduled++;
  }

  function supported() { return typeof window !== "undefined" && !!(window.AudioContext || window.webkitAudioContext) && typeof ReadableStream !== "undefined" && typeof fetch === "function"; }

  /** Bắt đầu phát `url` (luồng WAV). hooks.onState("running"|"suspended"), hooks.onError(err). Trả điều khiển {stop(), ctx, out}. */
  function output(url, hooks) {
    hooks = hooks || {};
    const Ctx = window.AudioContext || window.webkitAudioContext;
    const ctx = new Ctx({ latencyHint: "interactive" }), controller = new AbortController();
    const out = { ctx, next: 0, scheduled: 0, stopped: false, avgLead: LEAD, rate: 1.0, underruns: 0, dropped: 0 };
    if (hooks.sinkId && typeof ctx.setSinkId === "function") ctx.setSinkId(hooks.sinkId).catch(() => {});   // loa đã chọn; không hỗ trợ/đã rút ⇒ dùng loa mặc định
    const state = () => { if (hooks.onState) hooks.onState(ctx.state); };
    ctx.onstatechange = state; ctx.resume().then(state, state);
    (async () => {
      const response = await fetch(url, { credentials: "same-origin", signal: controller.signal });
      if (!response.ok || !response.body) throw new Error("Luồng âm thanh lỗi " + response.status);
      const reader = response.body.getReader();
      let head = new Uint8Array(0), info = null, rest = new Uint8Array(0);
      for (;;) {
        const { value, done } = await reader.read();
        if (done || out.stopped) break;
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
    })().catch((e) => { if (!out.stopped && e.name !== "AbortError" && hooks.onError) hooks.onError(e); });
    return {
      out, ctx,
      resume() { return ctx.resume().then(state, state); },
      stop() { out.stopped = true; try { controller.abort(); ctx.close().catch(() => {}); } catch (e) { /* đã đóng */ } },
    };
  }

  return { supported, output, schedulePcm, wavInfo, driftRate, LEAD, MAX_QUEUE };
});
