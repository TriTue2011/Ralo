// AudioWorklet gom mẫu micro ở luồng âm thanh và hạ tần số về PCM16 16 kHz (mặc định 640 mẫu = 40 ms; hỗ trợ 320 mẫu = 20 ms).
const MIC_CHUNK = 640;
const MIC_CHUNK_20MS = 320;
const MIC_CHUNK_40MS = 640;
const OUT_RATE = 16000;

function validChunkSize(v) {
  return (v === MIC_CHUNK_20MS || v === MIC_CHUNK_40MS) ? v : MIC_CHUNK;
}

function resampleTo16kInt16(input, inRate, state) {
  if (!state || typeof state !== "object") state = {};
  if (typeof state.pos !== "number") state.pos = 0;
  if (typeof state.prev !== "number") state.prev = 0;
  if (typeof state.hasPrev !== "boolean") state.hasPrev = false;
  if (typeof state.bufLen !== "number") state.bufLen = 0;
  const chunkSize = validChunkSize(state.chunkSamples);
  const chunks = [];

  if (!state.buf || state.buf.length !== chunkSize) {
    const oldBuf = state.buf;
    const oldLen = oldBuf ? Math.max(0, Math.min(state.bufLen, oldBuf.length)) : 0;
    let nextBuf = new Int16Array(chunkSize);
    let nextLen = 0;
    if (oldLen > 0) {
      let off = 0;
      while (oldLen - off >= chunkSize) {
        chunks.push(oldBuf.slice(off, off + chunkSize));
        off += chunkSize;
      }
      const rem = oldLen - off;
      if (rem > 0) {
        nextBuf.set(oldBuf.subarray(off, oldLen), 0);
        nextLen = rem;
      }
    }
    state.buf = nextBuf;
    state.bufLen = nextLen;
  }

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
    if (state.bufLen >= chunkSize) {
      chunks.push(state.buf);
      state.buf = new Int16Array(chunkSize);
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
    constructor(options) {
      super();
      const initChunk = options && options.processorOptions && options.processorOptions.chunkSamples;
      this._state = { chunkSamples: validChunkSize(initChunk) };
      if (this.port) {
        this.port.onmessage = (ev) => {
          const d = ev && ev.data;
          const next = d && d.chunkSamples;
          if (next === MIC_CHUNK_20MS || next === MIC_CHUNK_40MS) this._state.chunkSamples = next;
        };
      }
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
  module.exports = { resampleTo16kInt16, MIC_CHUNK, MIC_CHUNK_20MS, MIC_CHUNK_40MS };
}
