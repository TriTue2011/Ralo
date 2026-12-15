// AudioWorklet gom mẫu micro ở luồng âm thanh và hạ tần số về PCM16 16 kHz (640 mẫu = 40 ms).
const MIC_CHUNK = 640;
const OUT_RATE = 16000;

function resampleTo16kInt16(input, inRate, state) {
  if (!state || typeof state !== "object") state = {};
  if (typeof state.pos !== "number") state.pos = 0;
  if (typeof state.prev !== "number") state.prev = 0;
  if (typeof state.hasPrev !== "boolean") state.hasPrev = false;
  if (!state.buf || state.buf.length !== MIC_CHUNK) state.buf = new Int16Array(MIC_CHUNK);
  if (typeof state.bufLen !== "number") state.bufLen = 0;

  const chunks = [];
  if (!input || !input.length) return chunks;
  const rate = Number(inRate) > 0 ? Number(inRate) : 48000;
  const step = rate / OUT_RATE;
  const n = input.length;
  let pos = state.pos;

  while (pos <= n - 1 + 1e-9) {
    let val;
    if (pos < 0) {
      if (!state.hasPrev) {
        pos += step;
        continue;
      }
      const frac = pos + 1;
      val = state.prev + (input[0] - state.prev) * frac;
    } else {
      const idx = Math.floor(pos);
      const frac = pos - idx;
      if (idx >= n - 1) {
        if (frac > 1e-9) break;
        val = input[n - 1];
      } else {
        const s0 = input[idx];
        const s1 = input[idx + 1];
        val = s0 + (s1 - s0) * frac;
      }
    }

    const clamped = val < -1 ? -1 : val > 1 ? 1 : val;
    state.buf[state.bufLen++] = clamped < 0 ? clamped * 0x8000 : clamped * 0x7fff;
    if (state.bufLen >= MIC_CHUNK) {
      chunks.push(state.buf);
      state.buf = new Int16Array(MIC_CHUNK);
      state.bufLen = 0;
    }
    pos += step;
  }

  state.prev = input[n - 1];
  state.hasPrev = true;
  state.pos = pos - n;
  return chunks;
}

if (typeof AudioWorkletProcessor === "function" && typeof registerProcessor === "function") {
  class RaloMicProcessor extends AudioWorkletProcessor {
    constructor() {
      super();
      this._state = {};
    }
    process(inputs) {
      const input = inputs && inputs[0] && inputs[0][0];
      if (!input || !input.length) return true;
      const inRate = typeof sampleRate === "number" && sampleRate > 0 ? sampleRate : 48000;
      const chunks = resampleTo16kInt16(input, inRate, this._state);
      for (let i = 0; i < chunks.length; i++) {
        const buf = chunks[i].buffer;
        this.port.postMessage(buf, [buf]);
      }
      return true;
    }
  }
  registerProcessor("ralo-mic-processor", RaloMicProcessor);
}

if (typeof module === "object" && module.exports) {
  module.exports = { resampleTo16kInt16, MIC_CHUNK };
}
