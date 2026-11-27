// Phát tiếng cuộc gọi ĐỘ TRỄ THẤP (như Tele Rust): đọc luồng WAV bằng fetch + Web Audio, xếp lịch từng khối ~60 ms và BỎ khối khi hàng đợi
// dài quá 350 ms. Thẻ <audio> đệm luồng HTTP 1–3 s ⇒ «tiếng chậm như loa Google»; Web Audio thì không.
(function (root, factory) {
  const api = factory();
  if (typeof module === "object" && module.exports) module.exports = api;
  else root.LowLat = api;
})(typeof window === "undefined" ? globalThis : window, function () {
  const LEAD = 0.06, MAX_QUEUE = 0.35;

  function wavInfo(head) {
    if (head.length < 44 || String.fromCharCode(head[0], head[1], head[2], head[3]) !== "RIFF") return null;
    const v = new DataView(head.buffer, head.byteOffset, head.byteLength);
    return { channels: v.getUint16(22, true) || 1, rate: v.getUint32(24, true) || 16000, dataAt: 44 };
  }

  function schedulePcm(out, bytes, info) {
    const ctx = out.ctx, frameBytes = 2 * info.channels, frames = Math.floor(bytes.length / frameBytes);
    if (!frames) return;
    const now = ctx.currentTime;
    if (out.next < now + 0.02) out.next = now + LEAD;          // hết hàng đợi: bắt đầu lại với độ trễ nhỏ
    else if (out.next > now + MAX_QUEUE) return;               // trễ dồn lên: bỏ khối này để bắt kịp
    const buffer = ctx.createBuffer(info.channels, frames, info.rate);
    const view = new DataView(bytes.buffer, bytes.byteOffset, frames * frameBytes);
    for (let ch = 0; ch < info.channels; ch++) {
      const data = buffer.getChannelData(ch);
      for (let i = 0; i < frames; i++) data[i] = view.getInt16((i * info.channels + ch) * 2, true) / 32768;
    }
    const node = ctx.createBufferSource(); node.buffer = buffer; node.connect(ctx.destination);
    node.start(out.next); out.next += buffer.duration;
    out.scheduled++;
  }

  function supported() { return typeof window !== "undefined" && !!(window.AudioContext || window.webkitAudioContext) && typeof ReadableStream !== "undefined" && typeof fetch === "function"; }

  /** Bắt đầu phát `url` (luồng WAV). hooks.onState("running"|"suspended"), hooks.onError(err). Trả điều khiển {stop(), ctx, out}. */
  function output(url, hooks) {
    hooks = hooks || {};
    const Ctx = window.AudioContext || window.webkitAudioContext;
    const ctx = new Ctx({ latencyHint: "interactive" }), controller = new AbortController();
    const out = { ctx, next: 0, scheduled: 0, stopped: false };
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

  return { supported, output, schedulePcm, wavInfo, LEAD, MAX_QUEUE };
});
