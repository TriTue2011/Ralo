// Giải mã video H.264 độ trễ thấp qua WebSocket nhị phân + WebCodecs (tự hạ cấp về MJPEG/snapshot nếu trình duyệt không hỗ trợ).
(function (root, factory) {
  const api = factory();
  if (typeof module === "object" && module.exports) module.exports = api;
  else root.VideoWs = api;
})(typeof window === "undefined" ? globalThis : window, function () {
  const MAGIC = 0x52; // 'R'
  const CODEC_H264 = 1;
  const HEADER_BYTES = 10;
  const DECODE_TIMEOUT_MS = 4000;
  const FALLBACK_CODEC = "avc1.42e01f";

  function supported() {
    return typeof WebSocket === "function"
      && typeof VideoDecoder === "function"
      && typeof EncodedVideoChunk === "function";
  }

  function toBytesAndView(buf) {
    if (!buf) return null;
    if (buf instanceof ArrayBuffer) {
      return { bytes: new Uint8Array(buf), view: new DataView(buf) };
    }
    if (ArrayBuffer.isView(buf)) {
      return {
        bytes: new Uint8Array(buf.buffer, buf.byteOffset, buf.byteLength),
        view: new DataView(buf.buffer, buf.byteOffset, buf.byteLength),
      };
    }
    return null;
  }

  function parsePacket(buf) {
    const wrapped = toBytesAndView(buf);
    if (!wrapped || wrapped.bytes.length < HEADER_BYTES) return null;
    const { bytes, view } = wrapped;
    if (bytes[0] !== MAGIC) return null;
    const flags = bytes[1];
    const key = (flags & 1) !== 0;
    const codec = (flags >> 1) & 7;
    const ts90k = view.getUint32(2, false);
    const seq = view.getUint32(6, false);
    const payload = bytes.subarray(HEADER_BYTES);
    return { key, codec, ts90k, seq, payload };
  }

  function extractSps(annexb) {
    if (!annexb || !annexb.length) return null;
    const data = annexb instanceof Uint8Array ? annexb : new Uint8Array(annexb);
    const starts = [];
    for (let i = 0; i + 2 < data.length; i++) {
      if (data[i] === 0 && data[i + 1] === 0) {
        if (data[i + 2] === 1) {
          starts.push([i, i + 3]);
          i += 2;
        } else if (i + 3 < data.length && data[i + 2] === 0 && data[i + 3] === 1) {
          starts.push([i, i + 4]);
          i += 3;
        }
      }
    }
    for (let s = 0; s < starts.length; s++) {
      const nalStart = starts[s][1];
      const nalEnd = s + 1 < starts.length ? starts[s + 1][0] : data.length;
      if (nalStart < nalEnd && (data[nalStart] & 0x1f) === 7) {
        return data.subarray(nalStart, nalEnd);
      }
    }
    return null;
  }

  function codecFromSps(sps) {
    if (!sps || sps.length < 4) return FALLBACK_CODEC;
    const hex = (b) => Number(b & 0xff).toString(16).padStart(2, "0");
    return "avc1." + hex(sps[1]) + hex(sps[2]) + hex(sps[3]);
  }

  function wsUrl(path) {
    const ing = (typeof window !== "undefined" && window.__zIng) ? String(window.__zIng) : "";
    const rawPath = String(path || "");
    const fullPath = ing && !rawPath.startsWith(ing + "/") ? ing + rawPath : rawPath;
    if (typeof location === "undefined" || !location) return fullPath;
    let proto = location.protocol;
    let host = location.host;
    if ((!proto || !host) && (location.origin || location.href)) {
      try {
        const u = new URL(location.origin || location.href);
        if (!proto) proto = u.protocol;
        if (!host) host = u.host;
      } catch (e) { /* ignore */ }
    }
    const wsProto = proto === "https:" ? "wss:" : "ws:";
    return host ? (wsProto + "//" + host + fullPath) : fullPath;
  }

  function ensureCanvas(container, img) {
    if (!container) return null;
    let canvas = typeof container.querySelector === "function" ? container.querySelector(".vview-canvas") : null;
    if (!canvas && typeof document !== "undefined" && typeof document.createElement === "function") {
      canvas = document.createElement("canvas");
      canvas.className = "vview-canvas";
      if (img && img.parentNode === container && typeof container.insertBefore === "function") {
        container.insertBefore(canvas, img.nextSibling || null);
      } else if (typeof container.appendChild === "function") {
        container.appendChild(canvas);
      }
    }
    if (canvas) {
      canvas.hidden = false;
      if (canvas.classList) canvas.classList.remove("on");
    }
    return canvas;
  }

  function attach(opts) {
    const { container, img, urlPath, onLive, onResize, onFallback } = opts || {};
    if (!supported()) {
      if (typeof onFallback === "function") onFallback("unsupported");
      return null;
    }

    const canvas = ensureCanvas(container, img);
    if (!canvas) {
      if (typeof onFallback === "function") onFallback("no_container");
      return null;
    }

    let ws = null;
    let decoder = null;
    let decoderCodec = "";
    let ctx2d = null;
    let timeoutId = null;
    let stopped = false;
    let paused = false;
    let live = false;
    let fallenBack = false;
    let needKey = true;
    let lastSeq = null;

    const clearDecodeTimeout = () => {
      if (timeoutId !== null) {
        clearTimeout(timeoutId);
        timeoutId = null;
      }
    };

    const cleanupResources = () => {
      clearDecodeTimeout();
      if (ws) {
        ws.onopen = null;
        ws.onmessage = null;
        ws.onerror = null;
        ws.onclose = null;
        try {
          if (ws.readyState === 0 || ws.readyState === 1) ws.close();
        } catch (e) { /* ignore */ }
        ws = null;
      }
      if (decoder) {
        try {
          if (decoder.state !== "closed") decoder.close();
        } catch (e) { /* ignore */ }
        decoder = null;
      }
      if (canvas) {
        if (canvas.classList) canvas.classList.remove("on");
        if (typeof canvas.remove === "function") canvas.remove();
      }
      if (img && img.style) img.style.display = "";
    };

    const triggerFallback = (reason) => {
      if (stopped || fallenBack) return;
      fallenBack = true;
      stopped = true;
      cleanupResources();
      if (typeof onFallback === "function") onFallback(reason);
    };

    const armDecodeTimeout = () => {
      clearDecodeTimeout();
      if (stopped || fallenBack || paused || live) return;
      timeoutId = setTimeout(() => {
        timeoutId = null;
        if (!stopped && !fallenBack && !paused && !live) {
          triggerFallback("timeout");
        }
      }, DECODE_TIMEOUT_MS);
    };

    const onFrame = (frame) => {
      try {
        if (stopped || paused || fallenBack) return;
        const w = frame.displayWidth || frame.codedWidth || 0;
        const h = frame.displayHeight || frame.codedHeight || 0;
        if (w > 0 && h > 0) {
          if (canvas.width !== w) canvas.width = w;
          if (canvas.height !== h) canvas.height = h;
        }
        if (!ctx2d && typeof canvas.getContext === "function") {
          ctx2d = canvas.getContext("2d");
        }
        if (ctx2d && typeof ctx2d.drawImage === "function") {
          ctx2d.drawImage(frame, 0, 0, canvas.width || w, canvas.height || h);
        }
        if (canvas.classList) canvas.classList.add("on");
        if (img && img.style) img.style.display = "none";
        clearDecodeTimeout();
        live = true;
        if (typeof onLive === "function") onLive();
        if (w > 0 && h > 0 && typeof onResize === "function") onResize(w, h);
      } finally {
        if (frame && typeof frame.close === "function") frame.close();
      }
    };

    const ensureDecoder = (codec) => {
      if (!decoder || decoder.state === "closed") {
        decoder = new VideoDecoder({
          output: onFrame,
          error: () => triggerFallback("decoder_error"),
        });
        decoderCodec = "";
      }
      if (decoderCodec !== codec || decoder.state === "unconfigured") {
        decoder.configure({ codec, optimizeForLatency: true });
        decoderCodec = codec;
      }
    };

    try {
      ws = new WebSocket(wsUrl(urlPath));
      ws.binaryType = "arraybuffer";
    } catch (e) {
      triggerFallback("ws_open");
      return null;
    }

    ws.onmessage = (ev) => {
      if (stopped || paused || fallenBack || !ev || !ev.data) return;
      const pkt = parsePacket(ev.data);
      if (!pkt) return;
      if (pkt.codec !== CODEC_H264) {
        triggerFallback("codec");
        return;
      }
      if (lastSeq !== null && pkt.seq !== ((lastSeq + 1) >>> 0)) {
        needKey = true;
      }
      lastSeq = pkt.seq;
      if (needKey && !pkt.key) return;

      try {
        if (pkt.key) {
          needKey = false;
          const sps = extractSps(pkt.payload);
          const codec = sps ? codecFromSps(sps) : (decoderCodec || FALLBACK_CODEC);
          ensureDecoder(codec);
        } else if (!decoder || decoder.state !== "configured") {
          needKey = true;
          return;
        }
        decoder.decode(new EncodedVideoChunk({
          type: pkt.key ? "key" : "delta",
          timestamp: Math.round(pkt.ts90k * 1000 / 90),
          data: pkt.payload,
        }));
      } catch (e) {
        triggerFallback("decode");
      }
    };

    ws.onerror = () => triggerFallback("ws_error");
    ws.onclose = () => triggerFallback("ws_close");

    armDecodeTimeout();

    return {
      canvas,
      isLive: () => live,
      pause() {
        if (stopped || fallenBack || paused) return;
        paused = true;
        needKey = true;
        clearDecodeTimeout();
        if (canvas.classList) canvas.classList.remove("on");
        if (img && img.style) img.style.display = "";
      },
      resume() {
        if (stopped || fallenBack || !paused) return;
        paused = false;
        needKey = true;
        if (!live) armDecodeTimeout();
      },
      stop() {
        if (stopped) return;
        stopped = true;
        cleanupResources();
      },
    };
  }

  return { supported, parsePacket, extractSps, codecFromSps, wsUrl, attach };
});
