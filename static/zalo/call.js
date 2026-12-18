// Cửa sổ cuộc gọi TÁCH RỜI (/call): video đối tác + preview tự soi + điều khiển qua cầu nối với cửa sổ chính (hoặc trực tiếp khi chạy độc lập).
// Tuyệt đối KHÔNG gọi API media của trình duyệt ở cửa sổ phụ — mọi luồng mic/cam/loa trình duyệt nằm ở cửa sổ chính.
"use strict";
(function () {
  // Tick sau BỎ QUA nếu tick trước (yêu cầu mạng) chưa xong: mạng chậm không chất hàng chục yêu cầu treo (QUY-TAC-TAI-NGUYEN).
  const noOverlap = (fn) => { let since = 0, gen = 0; return () => { if (since && Date.now() - since < 30000) return undefined; const my = ++gen; since = Date.now(); const done = () => { if (gen === my) since = 0; }; let r; try { r = fn(); } catch (e) { done(); throw e; } return Promise.resolve(r).finally(done); }; };   // fetch ở trang này không có hạn chót: tick treo quá 30 s thì cho tick mới chạy (khỏi đứng mãi)
  const NS = "http://www.w3.org/2000/svg";
  const ICONS = {
    mic: '<rect x="9" y="3.5" width="6" height="11" rx="3"/><path d="M5.5 11.5a6.5 6.5 0 0 0 13 0M12 18v3"/>',
    mic_off: '<path d="M9 9v2.5a3 3 0 0 0 5.12 2.12M15 9.34V6.5a3 3 0 0 0-5.94-.6"/><path d="M17.6 15.1A6.5 6.5 0 0 1 5.5 11.5M12 18v3M3 3l18 18"/>',
    speaker: '<path d="M4 9.5v5h3.5L12 18.5v-13L7.5 9.5zM15.5 9a4 4 0 0 1 0 6M18 6.5a8 8 0 0 1 0 11"/>',
    speaker_off: '<path d="M12 6.5v3.2M12 14.3v4.2L7.5 14.5H4v-5h3.5l1.3-1.15M3 3l18 18"/>',
    cam: '<rect x="3.5" y="6.5" width="12" height="11" rx="2.2"/><path d="m15.5 11 5-3v8l-5-3z"/>',
    cam_off: '<path d="M15.5 10.5V8.7a2.2 2.2 0 0 0-2.2-2.2H8.5M15.5 15.5a2.2 2.2 0 0 1-2.2 2.2H5.7a2.2 2.2 0 0 1-2.2-2.2V8.7a2.2 2.2 0 0 1 1.2-1.96M15.5 11l5-3v8l-5-3zM3 3l18 18"/>',
    hang: '<path d="M3 14c4.5-4 13.5-4 18 0l-1.5 3-4-1.2v-2.3a10 10 0 0 0-7 0v2.3L4.5 17z"/>',
    phone: '<path d="M5 4h4l2 5-2.5 1.5a11 11 0 0 0 5 5L15 13l5 2v4a2 2 0 0 1-2 2A16 16 0 0 1 3 6a2 2 0 0 1 2-2z"/>',
    chev_down: '<path d="M6 9l6 6 6-6"/>',
  };
  const $ = (id) => document.getElementById(id);
  const svg = (n) => { const s = document.createElementNS(NS, "svg"); s.setAttribute("class", "i"); s.setAttribute("viewBox", "0 0 24 24"); s.setAttribute("aria-hidden", "true"); s.setAttribute("fill", "none"); s.setAttribute("stroke", "currentColor"); s.setAttribute("stroke-width", "1.7"); s.setAttribute("stroke-linecap", "round"); s.setAttribute("stroke-linejoin", "round"); s.innerHTML = ICONS[n] || ""; return s; };
  const h = (tag, props, ...kids) => {
    const el = document.createElement(tag);
    for (const [k, v] of Object.entries(props || {})) { if (k.startsWith("on") && typeof v === "function") el.addEventListener(k.slice(2), v); else if (v === true) el.setAttribute(k, ""); else if (v !== false && v != null) el.setAttribute(k, v); }
    for (const k of kids.flat()) if (k != null && k !== false) el.append(k.nodeType ? k : document.createTextNode(String(k)));
    return el;
  };
  if (!window.Look) { try { const t = JSON.parse(localStorage.getItem("zalo-look") || "null")?.theme || localStorage.getItem("zalo-theme"); if (t) document.documentElement.dataset.theme = t; } catch (e) { /* riêng tư */ } }

  const FFMPEG_MISSING_MSG = "Thiếu ffmpeg — không gửi/nhận được hình";
  const VUP_CAM_STORAGE_KEY = "zalo-vup-cam";
  const isRaloClient = () => {
    try {
      const ua = (typeof navigator !== "undefined" && typeof navigator.userAgent === "string") ? navigator.userAgent : "";
      return /(?:^|\s)RaloClient\/[A-Za-z0-9._-]+(?:\s|$)/.test(ua);
    } catch (_) { return false; }
  };
  function readAccountParam() {
    const search = (typeof location !== "undefined" && typeof location.search === "string" && location.search)
      ? location.search
      : (typeof location !== "undefined" && typeof location.href === "string" && location.href.includes("?")
        ? location.href.slice(location.href.indexOf("?"))
        : "");
    if (!search) return "";
    const qOnly = search.split("#")[0];
    if (typeof URLSearchParams === "function") {
      return String(new URLSearchParams(qOnly).get("account") || "").trim();
    }
    const q = qOnly.replace(/^\?/, "");
    for (const part of q.split("&")) {
      const idx = part.indexOf("=");
      const k = idx >= 0 ? part.slice(0, idx) : part;
      if (k === "account") {
        const raw = idx >= 0 ? part.slice(idx + 1) : "";
        try { return decodeURIComponent(raw.replace(/\+/g, " ")).trim(); } catch (e) { return raw.trim(); }
      }
    }
    return "";
  }
  const account = readAccountParam();
  const withAcct = (url) => {
    if (!account || typeof url !== "string" || !url.startsWith("/") || url.startsWith("//") || /[?&]account=/.test(url)) return url;
    return url + (url.includes("?") ? "&" : "?") + "account=" + encodeURIComponent(account);
  };
  const emptySrcEntry = () => ({ mode: "auto", value: "", deviceId: "", label: "" });
  const defaultSrc = () => ({ mic: emptySrcEntry(), speaker: emptySrcEntry(), camera: emptySrcEntry() });
  const normSrcEntry = (c) => {
    if (!c || typeof c !== "object") return emptySrcEntry();
    const mode = ["auto", "browser", "ha", "url", "off"].includes(c.mode) ? c.mode : "auto";
    return {
      mode,
      value: typeof c.value === "string" ? c.value.trim() : "",
      deviceId: typeof c.deviceId === "string" ? c.deviceId : "",
      label: typeof c.label === "string" ? c.label : "",
    };
  };
  const S = {
    account,
    call: null,
    friends: [],
    groups: [],
    contactsLoaded: false,
    cm: {
      id: "",
      mic: false,
      speaker: false,
      video: false,
      bmic: false,
      bcam: false,
      listen: false,
      ffmpegMissing: false,
      busy: "",
      loaded: false,
      t0: 0,
      pollT: 0,
      waitT: 0,
      gain: { mic: 100, speaker: 100 },
      src: defaultSrc(),
      volPop: "",
      srcMenu: "",
      initialAuto: true,
      standbyCamera: null,
      devs: null,
      haDev: null,
      hasBridge: false,
    },
    vup: { id: "", data: null, busy: false, notedKey: "" },
    vid: null,
    selfVid: null,
    closing: false,
    closeT: null,
    docked: false,
  };
  const CALLWIN_CMD_KEY = "zalo-callwin-cmd", CALLWIN_CLOSED_KEY = "zalo-callwin-closed", CALLWIN_BC_NAME = "ralo-callwin";
  let callWinBc = null;
  if (typeof BroadcastChannel === "function") {
    try { callWinBc = new BroadcastChannel(CALLWIN_BC_NAME); } catch (e) { callWinBc = null; }
  }
  let bridgePeerOrigin = "", bridgeTransport = "", bridgeCmdSeq = 0;
  const bridgeId = "cw-" + Date.now() + "-" + Math.random().toString(36).slice(2, 8);
  function callWinOrigin() {
    return typeof location !== "undefined" && location && typeof location.origin === "string" && location.origin && location.origin !== "null"
      ? location.origin
      : "";
  }
  function isAllowedOpenerOrigin(origin) {
    if (!origin || typeof origin !== "string" || origin === "null") return false;
    const selfOrigin = callWinOrigin();
    if (selfOrigin && origin === selfOrigin) return true;
    let u;
    try { u = new URL(origin); } catch (e) { return false; }
    if (u.protocol !== "http:" && u.protocol !== "https:") return false;
    const host = String(u.hostname || "").toLowerCase().replace(/^\[|\]$/g, "");
    if (!host) return false;
    if (host === "localhost" || host === "::1") return true;
    if (!host.includes(".")) {
      if (host.includes(":")) return host === "::1" || host.startsWith("fe80:") || host.startsWith("fc") || host.startsWith("fd");
      return true;
    }
    if (host.endsWith(".local") || host.endsWith(".lan") || host.endsWith(".home.arpa") || host.endsWith(".internal")) return true;
    const m = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/.exec(host);
    if (!m) return false;
    const a = Number(m[1]), b = Number(m[2]), c = Number(m[3]), d = Number(m[4]);
    if (a > 255 || b > 255 || c > 255 || d > 255) return false;
    if (a === 127 || a === 10) return true;
    if (a === 192 && b === 168) return true;
    if (a === 172 && b >= 16 && b <= 31) return true;
    if (a === 100 && b >= 64 && b <= 127) return true;
    if (a === 169 && b === 254) return true;
    return false;
  }
  function readReferrerOrigin() {
    if (typeof document === "undefined" || !document.referrer) return "";
    try {
      const u = new URL(document.referrer);
      return isAllowedOpenerOrigin(u.origin) ? u.origin : "";
    } catch (e) { return ""; }
  }
  function acctMatches(msgAcct) {
    const target = String(msgAcct || "").trim();
    return !target || !account || target === account;
  }
  function postBridgeMessage(payload) {
    const hasOpener = !!(typeof window !== "undefined" && window.opener && !window.opener.closed && typeof window.opener.postMessage === "function");
    const openerTarget = bridgePeerOrigin || readReferrerOrigin() || callWinOrigin();
    if (payload && payload.type === "ralo_callwin_cmd") {
      if (!payload.cmd_id) payload.cmd_id = bridgeId + ":" + (++bridgeCmdSeq);
      if (hasOpener && openerTarget && (bridgeTransport === "opener" || bridgeTransport !== "bc")) {
        try {
          window.opener.postMessage(payload, openerTarget);
          return true;
        } catch (e) { /* ignore */ }
      } else if (callWinBc && typeof callWinBc.postMessage === "function") {
        try {
          callWinBc.postMessage(payload);
          return true;
        } catch (e) { /* ignore */ }
      }
      return false;
    }
    let sent = false;
    if (hasOpener && openerTarget) {
      try {
        window.opener.postMessage(payload, openerTarget);
        sent = true;
      } catch (e) { /* ignore */ }
    }
    const skipBc = payload && payload.type === "ralo_callwin_ready" && bridgeTransport === "opener";
    if (!skipBc && callWinBc && typeof callWinBc.postMessage === "function") {
      try {
        callWinBc.postMessage(payload);
        sent = true;
      } catch (e) { /* ignore */ }
    }
    return sent;
  }
  function sendBridgeReady(callId) {
    const cid = callId !== undefined ? String(callId || "") : (S.call ? String(S.call.call_id || "") : "");
    return postBridgeMessage({ type: "ralo_callwin_ready", account, call_id: cid });
  }
  function sendBridgeCmd(cmd, payload) {
    const cid = S.call ? String(S.call.call_id || "") : "";
    const msg = Object.assign({ type: "ralo_callwin_cmd", account, call_id: cid, cmd }, (payload && typeof payload === "object") ? payload : {});
    return postBridgeMessage(msg);
  }
  let notifiedClosed = false;
  function notifyClosed() {
    if (notifiedClosed) return;
    notifiedClosed = true;
    const payload = { type: "ralo_callwin_closed", account, ts: Date.now() };
    postBridgeMessage(payload);
    try { localStorage.setItem(CALLWIN_CLOSED_KEY, JSON.stringify(payload)); } catch (e) { /* riêng tư */ }
  }
  function handleDockClose(msg) {
    if (!msg || typeof msg !== "object") return false;
    if (msg.cmd !== "close" && msg.type !== "ralo_callwin_close") return false;
    if (!acctMatches(msg.account)) return false;
    if (msg.call_id && S.call && String(msg.call_id) !== String(S.call.call_id)) return false;
    S.docked = true;
    clearTimeout(S.cm.pollT); S.cm.pollT = 0;
    clearTimeout(S.cm.waitT); S.cm.waitT = 0;
    clearTimeout(S.closeT); S.closeT = null;
    stopVideo();
    stopCwSelfVideo();
    if ($("cw-self")) $("cw-self").hidden = true;
    closeVupCamDialog(null);
    if ($("cw-st")) $("cw-st").textContent = "Đã đưa cuộc gọi về cửa sổ chính";
    try { window.close(); } catch (e) { /* ignore */ }
    return true;
  }
  function handleBridgeState(msg) {
    if (!msg || typeof msg !== "object" || msg.type !== "ralo_callwin_state") return false;
    if (!acctMatches(msg.account)) return false;
    if (msg.call_id && S.call && String(msg.call_id) !== String(S.call.call_id)) return false;
    const state = (msg.cm && typeof msg.cm === "object") ? msg.cm : msg;
    const normGain = (v, fb) => (v == null ? fb : (Number.isFinite(Number(v)) ? Number(v) : fb));
    S.cm.hasBridge = true;
    if ("bmic" in state) S.cm.bmic = !!state.bmic;
    if ("bcam" in state) S.cm.bcam = !!state.bcam;
    if ("listen" in state) S.cm.listen = !!state.listen;
    if ("mic" in state) S.cm.mic = !!state.mic;
    if ("speaker" in state) S.cm.speaker = !!state.speaker;
    if ("video" in state) S.cm.video = !!state.video;
    if ("ffmpegMissing" in state) S.cm.ffmpegMissing = !!state.ffmpegMissing;
    if ("initialAuto" in state) S.cm.initialAuto = !!state.initialAuto;
    if ("standbyCamera" in state) S.cm.standbyCamera = state.standbyCamera;
    if (state.devs && typeof state.devs === "object") S.cm.devs = state.devs;
    if (state.haDev && typeof state.haDev === "object") S.cm.haDev = state.haDev;
    if (state.gain && typeof state.gain === "object") {
      const curG = S.cm.gain || { mic: 100, speaker: 100 };
      S.cm.gain = {
        mic: (gainReq.mic.inFlight || gainReq.mic.queued !== null) ? curG.mic : normGain(state.gain.mic, curG.mic),
        speaker: (gainReq.speaker.inFlight || gainReq.speaker.queued !== null) ? curG.speaker : normGain(state.gain.speaker, curG.speaker),
      };
    }
    if (state.src && typeof state.src === "object") {
      S.cm.src = {
        mic: normSrcEntry(state.src.mic),
        speaker: normSrcEntry(state.src.speaker || state.src.spk),
        camera: normSrcEntry(state.src.camera || state.src.cam),
      };
    }
    if ("loaded" in state) S.cm.loaded = !!state.loaded;
    else if (S.call && (!msg.call_id || String(msg.call_id) === String(S.call.call_id))) S.cm.loaded = true;
    renderPanel();
    syncCwSelfVideo();
    return true;
  }
  function handleBridgeMessage(msg) {
    if (!msg || typeof msg !== "object") return false;
    if (handleDockClose(msg)) return true;
    return handleBridgeState(msg);
  }
  const MEDIA_ERR = { chua_co_camera: "chưa có camera — quy tắc (automation) của người này chưa chọn camera", chua_co_mic_url: "chưa có mic — quy tắc (automation) của người này chưa chọn mic", chua_co_speaker_url: "chưa có loa — quy tắc (automation) của người này chưa chọn loa", no_live_transport: "cuộc gọi chưa sẵn sàng", no_live_call: "không có cuộc gọi đang diễn ra", upgrade_video_unsupported: "Máy chủ không hỗ trợ chuyển cuộc gọi thoại sang video", video_ffmpeg_missing: FFMPEG_MISSING_MSG, khong_tim_thay_ffmpeg: FFMPEG_MISSING_MSG };
  const mediaErr = (e) => MEDIA_ERR[e] || e || "lỗi";
  const fmtErr = (e) => (typeof window !== "undefined" && window.RaloErrors && typeof window.RaloErrors.text === "function")
    ? window.RaloErrors.text(e)
    : String(e == null ? "" : e);
  function isVideoFfmpegMissing(a) {
    return !!(
      ((!a || !S.cm.id || S.cm.id === String(a.call_id)) && S.cm && S.cm.ffmpegMissing)
      || (a && (
        (a.media && (a.media.ffmpeg_missing || a.media.video_error === "video_ffmpeg_missing" || (a.media.video && a.media.video.error === "video_ffmpeg_missing")))
        || (a.diag && a.diag.video_ffmpeg_missing)
      ))
    );
  }
  let toastT = null;
  function toast(msg, ms) { const t = $("cw-toast"); if (!t) return; t.textContent = fmtErr(msg); t.hidden = false; clearTimeout(toastT); toastT = setTimeout(() => { t.hidden = true; }, ms || 4000); }
  async function api(path, method, body) {
    if (!(body && typeof body === "object" && "account" in body)) path = withAcct(path);
    const r = await fetch(path, method === "POST" ? { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body || {}), credentials: "same-origin" } : { credentials: "same-origin" });
    if (r.status === 401) { location.href = (window.__zIng || "") + "/login"; return { error: "chua_dang_nhap" }; }
    try { return await r.json(); } catch (e) { return { error: "HTTP " + r.status }; }
  }
  const fmtDur = (s) => { s = Math.max(0, Math.floor(s)); const m = Math.floor(s / 60); return String(m).padStart(2, "0") + ":" + String(s % 60).padStart(2, "0"); };
  const NAME_PLACEHOLDERS = new Set(["", "Tôi", "Người lạ", "Người dùng Ralo", "Nhóm Ralo"]);
  const isRealName = (v, id) => {
    const s = String(v == null ? "" : v).trim();
    return !!s && s !== String(id || "") && !NAME_PLACEHOLDERS.has(s);
  };
  const placeholderName = (type, stranger) => (type === "group" ? "Nhóm Ralo" : stranger ? "Người lạ" : "Người dùng Ralo");
  const contactName = (a) => {
    const tid = String((a && a.thread_id) || "");
    const list = a && a.type === "group" ? S.groups : S.friends;
    const hit = (list || []).find((r) => String(r.id) === tid);
    return (hit && isRealName(hit.name, tid)) ? String(hit.name).trim() : "";
  };
  const peerName = (a) => {
    const tid = String((a && a.thread_id) || "");
    if (a && isRealName(a.peer, tid)) return String(a.peer).trim();
    const fromContacts = contactName(a);
    if (fromContacts) return fromContacts;
    if (a && isRealName(a.name, tid)) return String(a.name).trim();
    return placeholderName(a && a.type, Boolean(a && a.contact_status === "stranger"));
  };
  let contactsInFlight = null;
  async function loadContacts() {
    if (contactsInFlight) return contactsInFlight;
    contactsInFlight = (async () => {
      try {
        const d = await api("/api/contacts", "GET");
        if (d && !d.error) {
          S.contactsLoaded = true;
          S.friends = (d.friends && d.friends.rows) || [];
          S.groups = (d.groups && d.groups.rows) || [];
          if (S.call) render();
        }
      } catch (e) { /* thử lại sau */ }
      finally { contactsInFlight = null; }
    })();
    return contactsInFlight;
  }
  let haDevInFlight = null;
  async function loadHaDevices() {
    if (isRaloClient()) {
      S.cm.haDev = { mic: [], speaker: [], camera: [] };
      return S.cm.haDev;
    }
    if (S.cm.haDev) return S.cm.haDev;
    if (haDevInFlight) return haDevInFlight;
    haDevInFlight = (async () => {
      try {
        const r = await api("/api/settings/ha_devices", "GET");
        if (r && !r.error && r.devices) S.cm.haDev = r.devices;
        else S.cm.haDev = S.cm.haDev || { mic: [], speaker: [], camera: [] };
      } catch (e) {
        S.cm.haDev = S.cm.haDev || { mic: [], speaker: [], camera: [] };
      } finally {
        haDevInFlight = null;
        if (S.cm.srcMenu) renderPanel();
      }
      return S.cm.haDev;
    })();
    return haDevInFlight;
  }

  // ---- hình đối tác + tự soi: luồng liên tục, tự chuyển sang ảnh mới nhất nếu luồng không lên (proxy/tunnel gom bộ đệm) ----
  function clearImg(el) {
    if (!el) return;
    el.onload = null; el.onerror = null;
    el.src = "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==";
    if (typeof el.removeAttribute === "function") el.removeAttribute("src");
  }
  function stopCwSelfVideo() {
    if (S.selfVid) {
      clearTimeout(S.selfVid.timer);
      S.selfVid.timer = null;
      S.selfVid.dead = true;
      S.selfVid = null;
    }
    const selfImg = $("cw-self-img"), selfOff = $("cw-self-off"), selfBox = $("cw-self");
    if (selfImg) {
      clearImg(selfImg);
      selfImg.hidden = true;
    }
    if (selfOff) selfOff.hidden = false;
    if (selfBox) {
      selfBox.classList.remove("cam-on");
      selfBox.classList.add("cam-off");
    }
  }
  function startCwSelfVideo(a) {
    const cid = String(a.call_id);
    if (S.selfVid && S.selfVid.id === cid) return;
    stopCwSelfVideo();
    const selfBox = $("cw-self"), selfImg = $("cw-self-img"), selfOff = $("cw-self-off");
    if (!selfBox || !selfImg || !selfOff) return;
    const enc = encodeURIComponent(a.call_id);
    const streamUrl = () => withAcct("/api/call/video/self/view?call_id=" + enc + "&t=" + Date.now());
    const snapUrl = () => withAcct("/api/call/video/self/snapshot?call_id=" + enc + "&t=" + Date.now());
    const sv = S.selfVid = { id: cid, mode: "stream", timer: null, snapSeq: 0, dead: false };
    const live = () => S.selfVid === sv && !sv.dead;
    selfBox.classList.remove("cam-off");
    selfBox.classList.add("cam-on");
    selfImg.hidden = false;
    selfOff.hidden = true;
    const snapLoop = () => {
      if (!live() || sv.mode !== "snap") return;
      const seq = ++sv.snapSeq;
      const img = new Image();
      img.onload = () => {
        if (!live() || sv.mode !== "snap" || seq !== sv.snapSeq) return;
        selfImg.src = img.src;
        sv.timer = setTimeout(snapLoop, 350);
      };
      img.onerror = () => {
        if (!live() || sv.mode !== "snap" || seq !== sv.snapSeq) return;
        sv.timer = setTimeout(snapLoop, 700);
      };
      img.src = snapUrl();
    };
    selfImg.onload = () => {
      if (!live()) return;
      clearTimeout(sv.timer);
    };
    sv.timer = setTimeout(() => {
      if (!live() || sv.mode !== "stream") return;
      sv.mode = "snap";
      clearImg(selfImg);
      snapLoop();
    }, 6000);
    selfImg.onerror = () => {
      if (!live() || sv.mode !== "stream") return;
      sv.mode = "snap";
      clearTimeout(sv.timer);
      clearImg(selfImg);
      sv.timer = setTimeout(snapLoop, 350);
    };
    selfImg.src = streamUrl();
  }
  function syncCwSelfVideo() {
    const selfBox = $("cw-self"), selfImg = $("cw-self-img"), selfOff = $("cw-self-off"), vbox = $("cw-vbox");
    if (!selfBox || !selfImg || !selfOff) return;
    const a = S.call;
    const answered = !!a && (a.status === "answered" || !!a.answered_at);
    const showSelf = answered && a.type === "video";
    if (!showSelf) {
      stopCwSelfVideo();
      selfBox.hidden = true;
      if (vbox && vbox.classList) vbox.classList.remove("swapped");
      return;
    }
    selfBox.hidden = false;
    const camActive = !!(S.cm.bcam || S.cm.video);
    if (camActive) {
      startCwSelfVideo(a);
    } else {
      stopCwSelfVideo();
    }
  }
  function isVideoCallActive(a, mc) {
    const counters = mc || (a && a.media && a.media.counters);
    return !!a && (a.type === "video" || !!(counters && counters.video_rx > 0) || !!(a.media && a.media.peer_video && a.media.peer_video.on));
  }
  function startVideo(a) {
    const id = String(a.call_id);
    if (S.vid && S.vid.id === id) return;
    const el = $("cw-vview"), box = $("cw-vbox"), enc = encodeURIComponent(a.call_id);
    if (S.vid) { clearTimeout(S.vid.timer); if (S.vid.probeTimer) { clearInterval(S.vid.probeTimer); S.vid.probeTimer = null; } if (S.vid.wsHandle) { try { S.vid.wsHandle.stop(); } catch (e) { /* ignore */ } S.vid.wsHandle = null; } S.vid.dead = true; clearImg(el); }
    const initPeerOn = (a.media && a.media.peer_video && typeof a.media.peer_video.on === "boolean") ? a.media.peer_video.on : null;
    const vv = S.vid = { id, mode: "stream", errors: 0, timer: null, probeTimer: null, wsHandle: null, peerVideoOn: initPeerOn, dead: false };
    box.classList.remove("on"); el.hidden = false;
    const live = () => S.vid === vv && !vv.dead;
    const streamUrl = () => withAcct("/api/call/video/view?call_id=" + enc + "&t=" + Date.now());
    const stopProbe = () => { if (vv.probeTimer) { clearInterval(vv.probeTimer); vv.probeTimer = null; } };
    const markReady = () => { if (!live() || vv.peerVideoOn === false) return; clearTimeout(vv.timer); stopProbe(); box.classList.add("on"); };
    const startProbe = () => {
      stopProbe();
      vv.probeTimer = setInterval(() => {
        if (!live() || vv.mode !== "stream" || vv.peerVideoOn === false) return stopProbe();
        if (el.naturalWidth > 0 && el.naturalHeight > 0) markReady();
      }, 250);
    };
    const snapLoop = () => {
      if (!live() || vv.mode !== "snap" || vv.peerVideoOn === false) return;
      const img = new Image();
      img.onload = () => { if (!live() || vv.peerVideoOn === false) return; el.src = img.src; box.classList.add("on"); vv.timer = setTimeout(snapLoop, 250); };
      img.onerror = () => { if (!live() || vv.peerVideoOn === false) return; vv.timer = setTimeout(snapLoop, 700); };
      img.src = withAcct("/api/call/video/snapshot?call_id=" + enc + "&t=" + Date.now());
    };
    vv.fallback = () => { if (!live() || vv.mode === "snap") return; vv.mode = "snap"; clearTimeout(vv.timer); stopProbe(); clearImg(el); if (vv.peerVideoOn !== false) snapLoop(); };
    const bindStreamHandlers = () => {
      el.onload = () => { if (!live()) return; if (vv.mode === "stream") markReady(); };
      el.onerror = () => {
        if (!live() || vv.mode !== "stream" || vv.peerVideoOn === false) return;
        stopProbe();
        box.classList.remove("on"); vv.errors++;
        if (vv.errors >= 2) return vv.fallback();
        clearTimeout(vv.timer);
        vv.timer = setTimeout(() => {
          if (!live() || vv.mode !== "stream" || vv.peerVideoOn === false) return;
          startStreamAttempt();
        }, 3000);
      };
    };
    const startStreamAttempt = () => {
      if (!live() || vv.mode !== "stream" || vv.peerVideoOn === false) return;
      bindStreamHandlers();
      el.src = streamUrl();
      startProbe();
      clearTimeout(vv.timer);
      vv.timer = setTimeout(() => { if (live() && vv.peerVideoOn !== false && !box.classList.contains("on")) vv.fallback(); }, 6000);
    };
    const startWsOrStream = () => {
      if (!live() || vv.peerVideoOn === false) return;
      if (typeof VideoWs !== "undefined" && VideoWs.supported()) {
        vv.mode = "ws";
        let fellBack = false;
        const handle = VideoWs.attach({
          container: box,
          img: el,
          urlPath: withAcct("/api/call/video/ws?call_id=" + enc),
          onLive: () => markReady(),
          onResize: () => {},
          onFallback: () => {
            if (fellBack || !live()) return;
            fellBack = true;
            vv.wsHandle = null;
            vv.mode = "stream";
            vv.errors = 0;
            if (vv.peerVideoOn !== false) startStreamAttempt();
          },
        });
        if (!fellBack) vv.wsHandle = handle;
        if (!handle && !fellBack) {
          vv.mode = "stream";
          startStreamAttempt();
        }
        return;
      }
      vv.mode = "stream";
      startStreamAttempt();
    };
    vv.setPeerVideo = (on) => {
      if (!live() || typeof on !== "boolean" || on === vv.peerVideoOn) return;
      const prev = vv.peerVideoOn;
      vv.peerVideoOn = on;
      if (on === false) {
        clearTimeout(vv.timer); vv.timer = null;
        stopProbe();
        box.classList.remove("on");
        if (vv.mode === "ws" && vv.wsHandle) vv.wsHandle.pause();
        else clearImg(el);
      } else if (prev === false && on === true) {
        vv.errors = 0;
        clearTimeout(vv.timer); vv.timer = null;
        if (vv.mode === "ws") {
          if (vv.wsHandle) vv.wsHandle.resume();
          else startWsOrStream();
        } else if (vv.mode === "snap") snapLoop();
        else startStreamAttempt();
      }
    };
    if (vv.peerVideoOn !== false) startWsOrStream();
  }
  function stopVideo() {
    if (S.vid) {
      clearTimeout(S.vid.timer);
      if (S.vid.probeTimer) { clearInterval(S.vid.probeTimer); S.vid.probeTimer = null; }
      if (S.vid.wsHandle) { try { S.vid.wsHandle.stop(); } catch (e) { /* ignore */ } S.vid.wsHandle = null; }
      S.vid.dead = true;
      S.vid = null;
    }
    const el = $("cw-vview");
    if (el) { el.hidden = true; clearImg(el); }
    if ($("cw-vbox")) $("cw-vbox").classList.remove("on");
    stopCwSelfVideo();
  }

  // ---- điều khiển ----
  async function refreshMedia() {
    const a = S.call; if (!a || S.cm.busy) return;
    const cid = String(a.call_id);
    try {
      const r = await api("/api/call/media", "POST", { call_id: a.call_id, action: "status" });
      if (S.cm.id !== cid || S.cm.busy) return;
      if (!r.error && r.ok !== false) applyCm(r);
    } catch (e) { /* mạng: lần sau */ }
    if (S.cm.id === cid && !S.cm.loaded) { S.cm.loaded = true; renderPanel(); }      // hỏi xong (được hay lỗi): không treo cổng
  }
  // Cổng thao tác (cùng luật với WebUI chính): nút mic/loa/camera chỉ hiện khi đã có trạng thái thật và máy chủ báo xong việc tự nối thiết bị (media.settling = false).
  const CONNECT_FALLBACK_MS = 6000;       // không thấy gói media đầu tiên trong chừng này thì vẫn hiện nút (cuộc gọi không treo ở dòng chờ)
  function mediaConnected(a) { const mc = a.media && a.media.counters; return !!mc && (((mc.rtp_rx || 0) - (mc.rtp_rx_dropped || 0)) > 0 || (mc.p2p_media_rx || 0) > 0); }
  function opsReady(a) { return S.cm.id === String(a.call_id) && S.cm.loaded && !!a.media && !a.media.settling && (mediaConnected(a) || performance.now() - (S.cm.t0 || 0) > CONNECT_FALLBACK_MS); }
  function syncWaitUi(a, answered, incoming) {
    const waitEl = $("cw-wait");
    if (!waitEl) return;
    const ffmpegMissing = !!(answered && isVideoFfmpegMissing(a));
    if (answered) {
      waitEl.textContent = ffmpegMissing ? FFMPEG_MISSING_MSG : "Đang chờ hình…";
    } else if (incoming) {
      waitEl.textContent = "Có cuộc gọi đến";
    } else {
      waitEl.textContent = "Đang đổ chuông…";
    }
    if (waitEl.classList) waitEl.classList.toggle("warn", ffmpegMissing);
  }
  function applyCm(r) {
    const on = (x) => !!x && x.alive !== false && !x.idle;      // bộ gửi im lặng chỉ giữ luồng, không phải mic đang bật
    const normGain = (v) => v == null ? 100 : (Number.isFinite(Number(v)) ? Number(v) : 100);
    S.cm = Object.assign(S.cm, { mic: on(r.mic), speaker: on(r.speaker), video: on(r.video) });
    if (r && typeof r === "object" && typeof r.standby_camera === "boolean") S.cm.standbyCamera = r.standby_camera;
    if (r && typeof r === "object" && ("ffmpeg_missing" in r || "video_error" in r || "video" in r)) {
      S.cm.ffmpegMissing = !!(r.ffmpeg_missing || r.video_error === "video_ffmpeg_missing" || (r.video && r.video.error === "video_ffmpeg_missing"));
    }
    if (r.gain && typeof r.gain === "object") {
      const curG = S.cm.gain || { mic: 100, speaker: 100 };
      S.cm.gain = {
        mic: (gainReq.mic.inFlight || gainReq.mic.queued !== null) ? curG.mic : normGain(r.gain.mic),
        speaker: (gainReq.speaker.inFlight || gainReq.speaker.queued !== null) ? curG.speaker : normGain(r.gain.speaker),
      };
    }
    if (S.call && (S.call.status === "answered" || !!S.call.answered_at)) syncWaitUi(S.call, true, false);
    renderPanel();
    syncCwSelfVideo();
  }
  async function toggleMedia(target) {
    const a = S.call; if (!a || S.cm.busy) return;
    const cid = String(a.call_id);
    const turnOn = !S.cm[target];
    const upgrade = target === "video" && turnOn && a.type !== "video";      // cuộc THOẠI mà bật camera = xin chuyển sang video
    if (upgrade) {
      S.cm.busy = "";
      if (a.type === "group") return;
      return requestVideoUpgrade();
    }
    if (target === "video" && a.type !== "video") return;
    S.cm.busy = target; renderPanel();
    try {
      const endpoint = target === "video" ? "/api/call/video" : "/api/call/media";
      const body = { call_id: a.call_id, action: turnOn ? "start" : "stop", target };
      if (isRaloClient() && target === "video" && turnOn) body.camera_url = "browser";
      const r = await api(endpoint, "POST", body);
      if (S.cm.id !== cid) return;
      if (r.error || r.ok === false) toast((turnOn ? "Không bật được " : "Không tắt được ") + ({ mic: "mic", speaker: "loa", video: "camera" })[target] + ": " + mediaErr(r.error), 6000);
      S.cm.busy = ""; if (!r.error && r.ok !== false) applyCm(r); else { renderPanel(); refreshMedia(); }
    } catch (e) { if (S.cm.id !== cid) return; S.cm.busy = ""; toast("Lỗi mạng khi điều khiển cuộc gọi", 4000); renderPanel(); }
  }
  const SRC_KIND_MAP = {
    mic: { srcKey: "mic", devsKey: "mic", haKey: "mic", target: "mic", label: "micro" },
    spk: { srcKey: "speaker", devsKey: "spk", haKey: "speaker", target: "speaker", label: "loa" },
    cam: { srcKey: "camera", devsKey: "cam", haKey: "camera", target: "video", label: "camera" },
  };
  async function selectSource(kind, rawChoice) {
    const meta = SRC_KIND_MAP[kind];
    const a = S.call;
    if (!meta || !a) return;
    const choice = normSrcEntry(rawChoice);
    if (!S.cm.src) S.cm.src = defaultSrc();
    S.cm.src[meta.srcKey] = choice;
    S.cm.srcMenu = "";
    S.cm.volPop = "";
    renderPanel();
    if (S.cm.hasBridge) {
      sendBridgeCmd("select_source", {
        kind,
        source_kind: meta.srcKey,
        target: meta.target,
        choice,
        mode: choice.mode,
        value: choice.value,
        deviceId: choice.deviceId,
        label: choice.label,
      });
      return;
    }
    const cid = String(a.call_id);
    if (choice.mode === "browser") {
      // Cửa sổ phụ không bao giờ tự mở thiết bị trình duyệt; dừng nguồn máy chủ để giữ loại trừ lẫn nhau và báo người dùng nếu chưa nối cửa sổ chính.
      if (meta.target !== "video" || a.type === "video") {
        if (S.cm[meta.target]) {
          try {
            const stopEp = meta.target === "video" ? "/api/call/video" : "/api/call/media";
            const sr = await api(stopEp, "POST", { call_id: a.call_id, action: "stop", target: meta.target });
            if (S.cm.id === cid && sr && !sr.error && sr.ok !== false) applyCm(sr);
          } catch (e) { /* ignore */ }
        }
      }
      sendBridgeCmd("select_source", { kind, source_kind: meta.srcKey, target: meta.target, choice, mode: choice.mode, value: choice.value, deviceId: choice.deviceId, label: choice.label });
      toast("Hãy mở cửa sổ chính để dùng " + meta.label + " của máy này", 4500);
      return;
    }
    // Trên cuộc gọi thoại, chọn nguồn camera chỉ lưu cấu hình — KHÔNG tự nâng cấp lên cuộc gọi video.
    if (meta.target === "video" && a.type !== "video") return;
    const endpoint = meta.target === "video" ? "/api/call/video" : "/api/call/media";
    if (choice.mode === "off") {
      S.cm.busy = meta.target; renderPanel();
      try {
        const r = await api(endpoint, "POST", { call_id: a.call_id, action: "stop", target: meta.target });
        if (S.cm.id !== cid) return;
        S.cm.busy = "";
        if (r && (r.error || r.ok === false)) toast("Không tắt được " + meta.label + ": " + mediaErr(r.error), 5000);
        else if (r) applyCm(r);
      } catch (e) { if (S.cm.id === cid) { S.cm.busy = ""; toast("Lỗi mạng khi điều khiển cuộc gọi", 4000); renderPanel(); } }
      return;
    }
    const body = { call_id: a.call_id, action: "start", target: meta.target };
    if (choice.mode === "ha" && choice.value) body.ha_device = choice.value;
    else if (choice.mode === "url" && choice.value) body.source = choice.value;
    else if (choice.mode === "auto") body.mode = "auto";
    S.cm.busy = meta.target; renderPanel();
    try {
      // Đảm bảo loại trừ lẫn nhau: tắt luồng trình duyệt (nếu từng gắn cờ) trước khi bật nguồn máy chủ/HA/URL.
      if (meta.srcKey === "mic") S.cm.bmic = false;
      else if (meta.srcKey === "speaker") S.cm.listen = false;
      else if (meta.srcKey === "camera") S.cm.bcam = false;
      const r = await api(endpoint, "POST", body);
      if (S.cm.id !== cid) return;
      S.cm.busy = "";
      if (r && (r.error || r.ok === false)) toast("Không nối được " + meta.label + ": " + mediaErr(r.error), 5000);
      else if (r) applyCm(r);
    } catch (e) { if (S.cm.id === cid) { S.cm.busy = ""; toast("Lỗi mạng khi điều khiển cuộc gọi", 4000); renderPanel(); } }
  }
  let vupAutoRejKey = "";
  let vupCdEl = null;
  let vupCamDlgResolve = null;
  function readSavedVupCam() {
    try {
      const raw = localStorage.getItem(VUP_CAM_STORAGE_KEY);
      if (!raw) return null;
      const parsed = JSON.parse(raw);
      return normSrcEntry(parsed);
    } catch (e) { return null; }
  }
  function saveVupCam(choice) {
    try { localStorage.setItem(VUP_CAM_STORAGE_KEY, JSON.stringify(normSrcEntry(choice))); } catch (e) { /* riêng tư */ }
  }
  let vupCamKeyHandler = null;
  function closeVupCamDialog(val) {
    if (vupCamKeyHandler && typeof document.removeEventListener === "function") {
      document.removeEventListener("keydown", vupCamKeyHandler, true);
      vupCamKeyHandler = null;
    }
    const existing = $("cw-vup-cam-dlg");
    if (existing && typeof existing.remove === "function") existing.remove();
    const resolve = vupCamDlgResolve;
    vupCamDlgResolve = null;
    if (typeof resolve === "function") resolve(val);
  }
  function shouldSkipVupCamPicker() {
    if (isRaloClient()) return false;
    return !!(
      S.cm.initialAuto
      && S.cm.standbyCamera === true
      && (!S.cm.src || !S.cm.src.camera || S.cm.src.camera.mode === "auto")
    );
  }
  function vupCamPayload(choice) {
    if (!choice || typeof choice !== "object") return {};
    if (choice.mode === "auto") return { mode: "auto" };
    if (choice.mode === "browser") return { camera_url: "browser" };
    if (choice.mode === "ha" && choice.value) return { ha_device: choice.value };
    if (choice.mode === "url" && choice.value) return { source: choice.value };
    if (choice.mode === "off") return { camera_url: "off" };
    return {};
  }
  async function pickVupCamera(isAccept) {
    const clientOnly = isRaloClient();
    if (!clientOnly && !S.cm.haDev) await loadHaDevices();
    closeVupCamDialog(null);
    return new Promise((resolve) => {
      vupCamDlgResolve = resolve;
      const saved = readSavedVupCam();
      const curCam = (S.cm.src && S.cm.src.camera && S.cm.src.camera.mode !== "auto") ? S.cm.src.camera : null;
      const initChoice = saved || curCam || { mode: "browser", value: "", deviceId: "", label: "" };
      const haCams = (!clientOnly && S.cm.haDev && Array.isArray(S.cm.haDev.camera)) ? S.cm.haDev.camera : [];
      const devCams = (S.cm.devs && Array.isArray(S.cm.devs.cam)) ? S.cm.devs.cam : [];
      const opts = [];
      if (!clientOnly) opts.push({ key: "auto", choice: { mode: "auto", value: "", deviceId: "", label: "" }, text: "Tự động (HA)" });
      opts.push({ key: "browser", choice: { mode: "browser", value: "", deviceId: "", label: "" }, text: "Thiết bị này (camera máy đang mở WebUI)" });
      for (const d of devCams) {
        const dId = String((d && (d.id || d.deviceId)) || "");
        const dLbl = String((d && (d.label || d.name)) || dId || "Camera");
        if (!dId) continue;
        opts.push({ key: "dev:" + dId, choice: { mode: "browser", value: "", deviceId: dId, label: dLbl }, text: "Thiết bị này · " + dLbl });
      }
      if (!clientOnly) {
        for (const d of haCams) {
          const hId = String((d && (d.id || d.entity_id || d.value)) || "");
          const hLbl = String((d && (d.name || d.label)) || hId || "Camera HA");
          if (!hId) continue;
          opts.push({ key: "ha:" + hId, choice: { mode: "ha", value: hId, deviceId: "", label: hLbl }, text: "Home Assistant · " + hLbl });
        }
        opts.push({ key: "url", choice: { mode: "url", value: initChoice.mode === "url" ? initChoice.value : "", deviceId: "", label: "" }, text: "Nhập URL (RTSP / HTTP)" });
      }
      opts.push({ key: "off", choice: { mode: "off", value: "", deviceId: "", label: "" }, text: "Tắt camera (chỉ xem bên kia)" });

      const matchKey = () => {
        if (initChoice.mode === "browser" && initChoice.deviceId) {
          const hit = opts.find((o) => o.key === "dev:" + initChoice.deviceId);
          if (hit) return hit.key;
        }
        if (!clientOnly && initChoice.mode === "ha" && initChoice.value) {
          const hit = opts.find((o) => o.key === "ha:" + initChoice.value);
          if (hit) return hit.key;
        }
        if (opts.some((o) => o.key === initChoice.mode)) return initChoice.mode;
        return "browser";
      };
      const initKey = matchKey();
      const sel = h("select", { class: "cw-vup-cam-sel", id: "cw-vup-cam-sel", "aria-label": "Chọn camera" },
        opts.map((o) => h("option", { value: o.key, selected: o.key === initKey }, o.text)));
      sel.value = initKey;
      const urlIn = h("input", {
        type: "text",
        class: "cw-vup-cam-url",
        id: "cw-vup-cam-url",
        placeholder: "rtsp:// hoặc http://",
        value: initChoice.mode === "url" ? initChoice.value : "",
        hidden: initKey !== "url",
      });
      const errEl = h("div", { class: "cw-vup-cam-err", role: "alert" });
      sel.addEventListener("change", () => {
        urlIn.hidden = sel.value !== "url";
        errEl.textContent = "";
      });
      const done = (val) => {
        closeVupCamDialog(val);
      };
      const onKey = (e) => {
        if (e && e.key === "Escape") {
          if (typeof e.stopPropagation === "function") e.stopPropagation();
          done(null);
        }
      };
      vupCamKeyHandler = onKey;
      const confirmPick = () => {
        const pickedOpt = opts.find((o) => o.key === sel.value) || opts[0];
        const chosen = Object.assign({}, pickedOpt.choice);
        if (chosen.mode === "url") {
          const u = String(urlIn.value || "").trim();
          if (!/^(rtsp|rtsps|http|https):\/\//i.test(u)) {
            errEl.textContent = "Nhập URL RTSP hoặc HTTP hợp lệ.";
            if (typeof urlIn.focus === "function") urlIn.focus();
            return;
          }
          chosen.value = u;
          chosen.label = u;
        }
        saveVupCam(chosen);
        if (!S.cm.src) S.cm.src = defaultSrc();
        S.cm.src.camera = normSrcEntry(chosen);
        done(chosen);
      };
      const dlg = h("div", { class: "cw-vup-cam-dlg", id: "cw-vup-cam-dlg", role: "dialog", "aria-modal": "true", "aria-label": "Chọn camera" },
        h("div", { class: "cw-vup-cam-box" },
          h("h3", { class: "cw-vup-cam-title" }, "Chọn camera khi bật video"),
          h("p", { class: "cw-vup-cam-sub" }, "Chọn nguồn camera dùng cho cuộc gọi video này."),
          sel,
          urlIn,
          errEl,
          h("div", { class: "cw-vup-cam-acts" },
            h("button", { type: "button", class: "cw-btn sec", id: "cw-vup-cam-cancel", onclick: () => done(null) }, "Huỷ"),
            h("button", { type: "button", class: "cw-btn ok", id: "cw-vup-cam-ok", onclick: confirmPick }, isAccept ? "Đồng ý bật video" : "Chuyển sang video"))));
      if (document.body && typeof document.body.append === "function") document.body.append(dlg);
      if (typeof document.addEventListener === "function") document.addEventListener("keydown", onKey, true);
      if (typeof sel.focus === "function") sel.focus();
    });
  }
  const toVupSec = (t) => { const n = Number(t); return Number.isFinite(n) && n > 0 ? (n > 1e12 ? n / 1000 : n) : 0; };
  function resetVupState(nextId) {
    S.vup = { id: nextId ? String(nextId) : "", data: null, busy: false, notedKey: "" };
    vupAutoRejKey = "";
    vupCdEl = null;
  }
  function getVideoUpgradeState(a) {
    if (!a) return null;
    const cid = String(a.call_id || "");
    const diagVu = a.diag && a.diag.video_upgrade && typeof a.diag.video_upgrade === "object" ? a.diag.video_upgrade : null;
    const localVu = (S.vup && S.vup.id === cid && S.vup.data && typeof S.vup.data === "object") ? S.vup.data : null;
    if (diagVu && localVu) {
      const diagReq = toVupSec(diagVu.requested_at || diagVu.at);
      const localReq = toVupSec(localVu.requested_at || localVu.at);
      if (localVu.optimistic) {
        if (diagVu.status === "pending" || diagReq >= (localVu.created_at || 0)) return diagVu;
        return localVu;
      }
      if (diagReq > localReq) return diagVu;
      if (localReq > diagReq) return localVu;
      if (diagVu.status === "pending" && localVu.status && localVu.status !== "pending") return localVu;
      if (localVu.status === "pending" && diagVu.status && diagVu.status !== "pending") return diagVu;
      return Object.assign({}, localVu, diagVu);
    }
    return diagVu || localVu || null;
  }
  function maybeNotifyVideoUpgrade(a, vu) {
    if (!a || !vu || vu.direction !== "out") return;
    if (vu.status !== "rejected" && vu.status !== "timeout" && vu.status !== "accepted") return;
    const cid = String(a.call_id || "");
    if (S.vup.id !== cid) S.vup = { id: cid, data: S.vup.id === cid ? S.vup.data : null, busy: false, notedKey: "" };
    const key = cid + "|" + String(vu.requested_at || vu.at || "") + "|" + vu.status;
    if (S.vup.notedKey === key) return;
    S.vup.notedKey = key;
    if (vu.status === "rejected") toast("Bên kia đã từ chối bật video", 5000);
    else if (vu.status === "timeout") toast("Bên kia không phản hồi yêu cầu bật video", 5000);
    else if (vu.status === "accepted") {
      toast("Đã chuyển sang cuộc gọi video", 4000);
      startVideo(a);
      syncCwSelfVideo();
    }
  }
  function renderVideoUpgrade(a) {
    const box = $("cw-vup");
    vupCdEl = null;
    if (!box) return;
    const answered = !!a && (a.status === "answered" || !!a.answered_at);
    if (!answered) {
      box.hidden = true;
      box.replaceChildren();
      return;
    }
    const vu = getVideoUpgradeState(a);
    if (!vu) {
      box.hidden = true;
      box.replaceChildren();
      return;
    }
    maybeNotifyVideoUpgrade(a, vu);
    if (vu.status !== "pending" || a.type === "video") {
      box.hidden = true;
      box.replaceChildren();
      return;
    }
    const reqAt = toVupSec(vu.requested_at || vu.at);
    const exp = toVupSec(vu.expires_at) || (reqAt ? reqAt + (Number(vu.timeout_s) || 30) : 0);
    const rem = exp ? Math.max(0, Math.ceil(exp - Date.now() / 1000)) : 30;
    const cd = h("span", { class: "vup-cd" }, " (" + rem + "s)");
    vupCdEl = cd;
    if (vu.direction === "in") {
      box.hidden = false;
      box.replaceChildren(h("div", { class: "vup-box", "data-vup": "incoming", role: "alertdialog", "aria-label": "Yêu cầu bật video" },
        h("div", { class: "vup-msg" }, h("span", { class: "vup-txt" }, peerName(a) + " muốn bật video"), cd),
        h("div", { class: "vup-acts" },
          h("button", { type: "button", class: "vup-ok", "data-vup-act": "accept", disabled: !!S.vup.busy, onclick: () => respondVideoUpgrade(true) }, "Đồng ý"),
          h("button", { type: "button", class: "vup-no", "data-vup-act": "reject", disabled: !!S.vup.busy, onclick: () => respondVideoUpgrade(false) }, "Từ chối"))));
      return;
    }
    if (vu.direction === "out") {
      box.hidden = false;
      box.replaceChildren(h("div", { class: "vup-box vup-wait", "data-vup": "outgoing", role: "status" },
        h("span", { class: "vup-txt" }, "Đang chờ bên kia đồng ý bật video…"),
        cd));
      return;
    }
    box.hidden = true;
    box.replaceChildren();
  }
  function tickVideoUpgrade() {
    const a = S.call;
    if (!a) return;
    const vu = getVideoUpgradeState(a);
    if (!vu || vu.status !== "pending" || a.type === "video") return;
    const reqAt = toVupSec(vu.requested_at || vu.at);
    const exp = toVupSec(vu.expires_at) || (reqAt ? reqAt + (Number(vu.timeout_s) || 30) : 0);
    if (!exp) return;
    const rem = Math.max(0, Math.ceil(exp - Date.now() / 1000));
    if (vupCdEl) vupCdEl.textContent = " (" + rem + "s)";
    if (rem <= 0 && vu.direction === "in") {
      const autoKey = String(a.call_id) + "|" + String(vu.requested_at || vu.at || exp || "");
      if (vupAutoRejKey !== autoKey && !S.vup.busy) {
        vupAutoRejKey = autoKey;
        respondVideoUpgrade(false);
      }
    }
  }
  async function requestVideoUpgrade() {
    const a = S.call;
    if (!a || S.vup.busy || a.type === "video" || a.type === "group") return;
    const curVu = getVideoUpgradeState(a);
    if (curVu && curVu.status === "pending") return;
    const cid = String(a.call_id);
    let chosenCam = null;
    if (!shouldSkipVupCamPicker()) {
      chosenCam = await pickVupCamera(false);
      if (!chosenCam || !S.call || String(S.call.call_id) !== cid) return;
    }
    S.vup.busy = true;
    renderPanel();
    renderVideoUpgrade(a);
    try {
      const body = Object.assign({ call_id: a.call_id, action: "request" }, vupCamPayload(chosenCam));
      const r = await api("/api/call/upgrade_video", "POST", body);
      if (r && (r.error || r.ok === false)) {
        toast("Không xin chuyển sang video được: " + mediaErr(r.error || r.detail), 6000);
      } else if (S.call && String(S.call.call_id) === cid) {
        if (chosenCam && chosenCam.mode === "browser") {
          sendBridgeCmd("upgrade_camera", { choice: chosenCam, accepted: false });
        }
        const nowSec = Date.now() / 1000;
        const serverVu = (r && r.video_upgrade) || (r && r.diag && r.diag.video_upgrade) || null;
        const vu = serverVu || { direction: "out", status: "pending", requested_at: nowSec, at: nowSec, expires_at: nowSec + (Number(r && r.timeout_s) || 30), created_at: nowSec, optimistic: true };
        S.vup = { id: cid, data: vu, busy: false, notedKey: S.vup.id === cid ? S.vup.notedKey : "" };
        if (serverVu) {
          if (!S.call.diag || typeof S.call.diag !== "object") S.call.diag = {};
          S.call.diag.video_upgrade = serverVu;
        }
        await loadCalls();
      }
    } catch (e) {
      toast("Lỗi mạng khi điều khiển cuộc gọi", 4000);
    } finally {
      if (!S.call || String(S.call.call_id) === cid || S.vup.id === cid) S.vup.busy = false;
      renderPanel();
      renderVideoUpgrade(S.call);
    }
  }
  async function respondVideoUpgrade(accept) {
    const a = S.call;
    if (!a || S.vup.busy) return;
    const cid = String(a.call_id);
    const curVu = getVideoUpgradeState(a);
    const reqAt = curVu ? (curVu.requested_at || curVu.at || 0) : 0;
    const prevDir = (curVu && curVu.direction) || "in";
    let chosenCam = null;
    if (accept && !shouldSkipVupCamPicker()) {
      chosenCam = await pickVupCamera(true);
      if (!chosenCam || !S.call || String(S.call.call_id) !== cid) return;
    }
    S.vup.busy = true;
    renderVideoUpgrade(a);
    try {
      const action = accept ? "accept" : "reject";
      const body = Object.assign({ call_id: a.call_id, action }, accept ? vupCamPayload(chosenCam) : {});
      const r = await api("/api/call/upgrade_video", "POST", body);
      if (r && (r.error || r.ok === false)) {
        toast((accept ? "Không đồng ý bật video được: " : "Không từ chối bật video được: ") + mediaErr(r.error || r.detail), 6000);
      } else if (S.call && String(S.call.call_id) === cid) {
        if (accept && chosenCam && chosenCam.mode === "browser") {
          sendBridgeCmd("upgrade_camera", { choice: chosenCam, accepted: true });
        }
        const nextVu = { direction: prevDir, status: accept ? "accepted" : "rejected", requested_at: reqAt };
        S.vup = { id: cid, data: nextVu, busy: false, notedKey: S.vup.id === cid ? S.vup.notedKey : "" };
        if (accept) S.call.type = "video";
        if (!S.call.diag || typeof S.call.diag !== "object") S.call.diag = {};
        S.call.diag.video_upgrade = nextVu;
        if (accept) {
          startVideo(S.call);
          syncCwSelfVideo();
        }
        await loadCalls();
      }
    } catch (e) {
      toast("Lỗi mạng khi điều khiển cuộc gọi", 4000);
    } finally {
      if (!S.call || String(S.call.call_id) === cid || S.vup.id === cid) S.vup.busy = false;
      renderPanel();
      renderVideoUpgrade(S.call);
    }
  }
  const gainReq = { mic: { seq: 0, inFlight: false, queued: null, lastSent: null, callId: "" }, speaker: { seq: 0, inFlight: false, queued: null, lastSent: null, callId: "" } };
  async function changeGain(target, step) {
    const a = S.call; if (!a) return;
    const cid = String(a.call_id);
    try {
      const r = await api("/api/call/media", "POST", { call_id: a.call_id, action: "gain", target, step });
      if (S.cm.id !== cid) return;
      if (r.error || r.ok === false) return toast("Không chỉnh được âm lượng " + (target === "mic" ? "mic" : "loa") + ": " + mediaErr(r.error), 4000);
      S.cm.gain = Object.assign({}, S.cm.gain, r.gain || {}); renderPanel();
    } catch (e) { if (S.cm.id !== cid) return; toast("Lỗi mạng khi chỉnh âm lượng", 4000); }
  }
  async function setGain(target, level) {
    const t = target === "spk" ? "speaker" : target;
    if (t !== "mic" && t !== "speaker") return;
    const a = S.call; if (!a) return;
    const cid = String(a.call_id);
    const clamped = Math.max(0, Math.min(300, Math.round(Number(level) || 0)));
    if (!S.cm.gain) S.cm.gain = { mic: 100, speaker: 100 };
    const cur = Number.isFinite(Number(S.cm.gain[t])) ? Number(S.cm.gain[t]) : 100;
    const st = gainReq[t];
    if (st.callId !== cid) { st.callId = cid; st.seq = 0; st.inFlight = false; st.queued = null; st.lastSent = null; }
    if (!st.inFlight && st.queued === null && clamped === cur) return;
    if (st.inFlight && st.queued === null && st.lastSent === clamped) return;
    ++st.seq;
    st.queued = clamped;
    if (st.inFlight) return;
    st.inFlight = true;
    try {
      while (st.queued !== null) {
        const desired = st.queued;
        st.queued = null;
        const sendSeq = st.seq;
        st.lastSent = desired;
        const r = await api("/api/call/media", "POST", { call_id: a.call_id, action: "gain", target: t, level: desired });
        if (S.cm.id !== cid) return;
        if (r.error || r.ok === false) {
          if (st.seq === sendSeq && st.queued === null) toast("Không chỉnh được âm lượng " + (t === "mic" ? "mic" : "loa") + ": " + mediaErr(r.error), 4000);
        } else if (st.seq === sendSeq && st.queued === null) {
          S.cm.gain = Object.assign({}, S.cm.gain, r.gain || { [t]: desired });
          renderPanel();
        }
      }
    } catch (e) {
      if (S.cm.id === cid && st.queued === null) toast("Lỗi mạng khi chỉnh âm lượng", 4000);
    } finally {
      st.inFlight = false;
    }
  }
  async function endCall() { const a = S.call; if (!a) return; try { const r = await api("/api/call/end", "POST", { call_id: a.call_id }); if (r.error) toast("Lỗi kết thúc cuộc gọi: " + fmtErr(r.error), 5000); await loadCalls(); } catch (e) { toast("Lỗi mạng khi điều khiển cuộc gọi", 5000); } }
  async function answerCall() {
    const a = S.call; if (!a) return;
    const body = isRaloClient()
      ? { call_id: a.call_id, mic_url: "off", speaker_url: "off", camera_url: (a && a.type === "video") ? "browser" : "off", auto_mic: false, auto_video_on_request: false }
      : { call_id: a.call_id };
    try { const r = await api("/api/call/answer", "POST", body); if (r.error || r.ok === false) toast("Không nghe máy được: " + (r.error || r.detail || "không rõ"), 6000); await loadCalls(); } catch (e) { toast("Lỗi mạng khi điều khiển cuộc gọi", 5000); }
  }
  async function rejectCall() { const a = S.call; if (!a) return; try { const r = await api("/api/call/reject", "POST", { call_id: a.call_id }); if (r.error || r.ok === false) toast("Không từ chối được: " + (r.error || r.detail || "không rõ"), 6000); await loadCalls(); } catch (e) { toast("Lỗi mạng khi điều khiển cuộc gọi", 5000); } }

  // ---- vẽ ----
  let volDebounceT = 0;
  let showUrlInputFor = "";
  let lastOpenTgSig = "";
  function buildVolPopover(popKind) {
    const gainKey = popKind === "spk" ? "speaker" : "mic";
    const label = popKind === "spk" ? "Âm lượng loa" : "Âm lượng mic";
    const rawGain = S.cm.gain && Number.isFinite(Number(S.cm.gain[gainKey])) ? Number(S.cm.gain[gainKey]) : 100;
    const curVal = Math.max(0, Math.min(300, Math.round(rawGain)));
    const valEl = h("span", { class: "zcall-vol-val" }, curVal + "%");
    const rng = h("input", {
      type: "range",
      class: "zcall-vol-rng",
      min: "0",
      max: "300",
      step: "10",
      value: String(curVal),
      "aria-label": label,
      oninput: (e) => {
        const next = Math.max(0, Math.min(300, Math.round(Number(e && e.target ? e.target.value : curVal) || 0)));
        valEl.textContent = next + "%";
        clearTimeout(volDebounceT);
        volDebounceT = setTimeout(() => { setGain(gainKey, next); }, 120);
      },
      onchange: (e) => {
        clearTimeout(volDebounceT);
        const next = Math.max(0, Math.min(300, Math.round(Number(e && e.target ? e.target.value : curVal) || 0)));
        setGain(gainKey, next);
      },
    });
    rng.value = String(curVal);
    return h("div", {
      class: "zcall-vol-pop",
      "data-vol-pop": popKind,
      role: "group",
      "aria-label": label,
      onclick: (e) => { if (e && typeof e.stopPropagation === "function") e.stopPropagation(); },
    },
      h("span", { class: "zcall-vol-lbl" }, popKind === "spk" ? "Loa" : "Mic"),
      rng,
      valEl);
  }
  function buildSrcMenu(kind) {
    const meta = SRC_KIND_MAP[kind];
    if (!meta) return null;
    const clientOnly = isRaloClient();
    const cur = (S.cm.src && S.cm.src[meta.srcKey]) || emptySrcEntry();
    if (!clientOnly && !S.cm.haDev) loadHaDevices();
    const devList = (S.cm.devs && Array.isArray(S.cm.devs[meta.devsKey])) ? S.cm.devs[meta.devsKey] : [];
    const haList = (!clientOnly && S.cm.haDev && Array.isArray(S.cm.haDev[meta.haKey])) ? S.cm.haDev[meta.haKey] : [];
    const makeItem = (text, active, onPick) => h("button", {
      type: "button",
      role: "menuitemradio",
      class: "zcall-menu-item" + (active ? " active" : ""),
      "aria-checked": active ? "true" : "false",
      onclick: (e) => {
        if (e && typeof e.stopPropagation === "function") e.stopPropagation();
        showUrlInputFor = "";
        onPick();
      },
    }, (active ? "✓ " : "") + text);

    const items = [];
    if (!clientOnly) {
      items.push(makeItem("Tự động (HA)", cur.mode === "auto", () => selectSource(kind, { mode: "auto", value: "", deviceId: "", label: "" })));
    }
    items.push(makeItem(devList.length ? "Thiết bị này (mặc định)" : "Thiết bị này", cur.mode === "browser" && !cur.deviceId, () => selectSource(kind, { mode: "browser", value: "", deviceId: "", label: "" })));
    for (const d of devList) {
      const dId = String((d && (d.id || d.deviceId)) || "");
      const dLbl = String((d && (d.label || d.name)) || dId || "Thiết bị");
      if (!dId) continue;
      items.push(makeItem("Thiết bị này · " + dLbl, cur.mode === "browser" && cur.deviceId === dId, () => selectSource(kind, { mode: "browser", value: "", deviceId: dId, label: dLbl })));
    }
    if (!clientOnly) {
      if (!S.cm.haDev) {
        items.push(h("div", { class: "zcall-menu-note" }, "Đang tải thiết bị HA…"));
      } else if (haList.length) {
        items.push(h("div", { class: "zcall-menu-sep" }, "Home Assistant"));
        for (const d of haList) {
          const hId = String((d && (d.id || d.entity_id || d.value)) || "");
          const hLbl = String((d && (d.name || d.label)) || hId || "Thiết bị HA");
          if (!hId) continue;
          items.push(makeItem("HA · " + hLbl, cur.mode === "ha" && cur.value === hId, () => selectSource(kind, { mode: "ha", value: hId, deviceId: "", label: hLbl })));
        }
      }
      const urlItem = h("button", {
        type: "button",
        role: "menuitemradio",
        class: "zcall-menu-item" + (cur.mode === "url" ? " active" : ""),
        "aria-checked": cur.mode === "url" ? "true" : "false",
        onclick: (e) => {
          if (e && typeof e.stopPropagation === "function") e.stopPropagation();
          showUrlInputFor = showUrlInputFor === kind ? "" : kind;
          renderPanel();
        },
      }, (cur.mode === "url" ? "✓ " : "") + "Nhập URL" + (cur.mode === "url" && cur.value ? " (" + cur.value + ")" : ""));
      items.push(urlItem);

      if (showUrlInputFor === kind) {
        const urlIn = h("input", {
          type: "text",
          class: "zcall-url-in",
          placeholder: kind === "spk" ? "http://… (loa)" : "rtsp:// hoặc http://",
          value: cur.mode === "url" ? cur.value : "",
        });
        const urlErr = h("div", { class: "zcall-url-err" });
        const applyUrl = () => {
          const val = String(urlIn.value || "").trim();
          if (!/^(rtsp|rtsps|http|https):\/\//i.test(val)) {
            urlErr.textContent = "URL phải bắt đầu bằng rtsp:// hoặc http://";
            if (typeof urlIn.focus === "function") urlIn.focus();
            return;
          }
          showUrlInputFor = "";
          selectSource(kind, { mode: "url", value: val, deviceId: "", label: val });
        };
        urlIn.addEventListener("keydown", (e) => {
          if (e && e.key === "Enter") {
            if (typeof e.preventDefault === "function") e.preventDefault();
            applyUrl();
          }
        });
        items.push(h("div", {
          class: "zcall-url-form",
          onclick: (e) => { if (e && typeof e.stopPropagation === "function") e.stopPropagation(); },
        }, urlIn, urlErr, h("button", { type: "button", class: "zcall-url-go", onclick: applyUrl }, "Áp dụng")));
      }
    }

    items.push(makeItem("Tắt", cur.mode === "off", () => selectSource(kind, { mode: "off", value: "", deviceId: "", label: "" })));
    return h("div", {
      class: "zcall-menu zcall-src-menu",
      role: "menu",
      "data-src-menu": kind,
      onclick: (e) => { if (e && typeof e.stopPropagation === "function") e.stopPropagation(); },
    }, items);
  }
  function renderPanel() {
    const a = S.call, answered = !!a && (a.status === "answered" || !!a.answered_at);
    const tg = $("cw-toggles"), gn = $("cw-gains"), acts = $("cw-acts");
    if (!tg || !acts) return;
    if (gn) { gn.replaceChildren(); gn.hidden = true; }
    if (!a) {
      lastOpenTgSig = "";
      tg.replaceChildren();
      acts.replaceChildren();
      return;
    }
    const incoming = a.direction === "in" && a.status === "incoming" && !a.answered_at;
    const ready = answered && opsReady(a);
    const vu = getVideoUpgradeState(a);
    const vupPending = !!(vu && vu.status === "pending");
    if (answered && !ready && !S.cm.pollT) S.cm.pollT = setTimeout(() => { S.cm.pollT = 0; loadCalls(); }, 400);

    if (answered && !ready) {
      lastOpenTgSig = "";
      tg.replaceChildren(h("div", { class: "ops-wait", role: "status" }, "Đang nối với máy chủ, mic, loa, camera…"));
    } else if (ready) {
      const micOn = !!(S.cm.bmic || S.cm.mic) && (!S.cm.src || !S.cm.src.mic || S.cm.src.mic.mode !== "off");
      const camOn = !!(S.cm.bcam || S.cm.video) && (!S.cm.src || !S.cm.src.camera || S.cm.src.camera.mode !== "off");
      const spkGain = (S.cm.gain && Number.isFinite(Number(S.cm.gain.speaker))) ? Number(S.cm.gain.speaker) : 100;
      const micGain = (S.cm.gain && Number.isFinite(Number(S.cm.gain.mic))) ? Number(S.cm.gain.mic) : 100;
      const spkOn = !!(S.cm.listen || S.cm.speaker) && spkGain > 0 && (!S.cm.src || !S.cm.src.speaker || S.cm.src.speaker.mode !== "off");
      const isVideo = a.type === "video";
      const openSig = JSON.stringify([
        a.call_id, a.type, micOn, camOn, spkOn, micGain, spkGain, S.cm.busy,
        S.vup.busy, vupPending, S.cm.volPop, S.cm.srcMenu, showUrlInputFor,
        S.cm.src, S.cm.haDev ? Object.keys(S.cm.haDev) : null,
      ]);
      const preserveOpenPop = !!((S.cm.volPop || S.cm.srcMenu) && tg.children && tg.children.length > 0 && lastOpenTgSig === openSig);
      if (!preserveOpenPop) {
        lastOpenTgSig = (S.cm.volPop || S.cm.srcMenu) ? openSig : "";
        const pickCaret = (kind, title) => h("button", {
          type: "button",
          class: "zcall-caret" + (S.cm.srcMenu === kind ? " open" : ""),
          "data-pick": kind,
          "aria-haspopup": "menu",
          "aria-expanded": S.cm.srcMenu === kind ? "true" : "false",
          title,
          "aria-label": title,
          onclick: (e) => {
            if (e && typeof e.stopPropagation === "function") e.stopPropagation();
            showUrlInputFor = "";
            S.cm.volPop = "";
            S.cm.srcMenu = S.cm.srcMenu === kind ? "" : kind;
            if (S.cm.srcMenu && !S.cm.haDev && !isRaloClient()) loadHaDevices();
            renderPanel();
          },
        }, svg("chev_down"));

        const micGrp = h("div", { class: "zcall-grp", "data-kind": "mic" },
          h("button", {
            type: "button",
            class: "zcall-btn " + (micOn ? "on" : "off"),
            "data-ctrl": "mic",
            "data-state": micOn ? "on" : "off",
            "aria-pressed": micOn ? "true" : "false",
            "aria-expanded": S.cm.volPop === "mic" ? "true" : "false",
            title: "Âm lượng micro (" + Math.round(micGain) + "%)",
            "aria-label": "Âm lượng micro",
            onclick: (e) => {
              if (e && typeof e.stopPropagation === "function") e.stopPropagation();
              S.cm.srcMenu = "";
              showUrlInputFor = "";
              S.cm.volPop = S.cm.volPop === "mic" ? "" : "mic";
              renderPanel();
            },
          }, svg(micOn ? "mic" : "mic_off"), h("span", { class: "sr-only" }, micOn ? "Mic đang bật" : "Mic đang tắt")),
          pickCaret("mic", "Chọn nguồn micro"),
          S.cm.volPop === "mic" ? buildVolPopover("mic") : null,
          S.cm.srcMenu === "mic" ? buildSrcMenu("mic") : null);

        const midCtrl = isVideo
          ? h("div", { class: "zcall-grp", "data-kind": "cam" },
              h("button", {
                type: "button",
                class: "zcall-btn " + (camOn ? "on" : "off"),
                "data-ctrl": "cam",
                "data-state": camOn ? "on" : "off",
                "aria-pressed": camOn ? "true" : "false",
                disabled: !!S.cm.busy,
                title: camOn ? "Tắt camera" : "Bật camera",
                "aria-label": camOn ? "Tắt camera" : "Bật camera",
                onclick: () => {
                  if (S.cm.hasBridge) sendBridgeCmd("toggle_camera", { on: !camOn });
                  else toggleMedia("video");
                },
              }, svg(camOn ? "cam" : "cam_off"), h("span", { class: "sr-only" }, camOn ? "Camera đang bật" : "Camera đang tắt")),
              pickCaret("cam", "Chọn nguồn camera"),
              S.cm.srcMenu === "cam" ? buildSrcMenu("cam") : null)
          : (a.type !== "group"
              ? h("button", {
                  class: "zcall-btn cw-tg cw-vup-btn" + (vupPending ? " on" : ""),
                  type: "button",
                  "data-ctrl": "upgrade_video",
                  "data-vup-act": "request",
                  disabled: !!(S.vup.busy || vupPending),
                  title: "Chuyển sang video",
                  "aria-label": "Chuyển sang video",
                  onclick: requestVideoUpgrade,
                }, svg("cam"), h("span", { class: "sr-only" }, "Chuyển sang video"))
              : null);

        const spkGrp = h("div", { class: "zcall-grp", "data-kind": "spk" },
          h("button", {
            type: "button",
            class: "zcall-btn " + (spkOn ? "on" : "off"),
            "data-ctrl": "spk",
            "data-state": spkOn ? "on" : "off",
            "aria-pressed": spkOn ? "true" : "false",
            "aria-expanded": S.cm.volPop === "spk" ? "true" : "false",
            title: "Âm lượng loa (" + Math.round(spkGain) + "%)",
            "aria-label": "Âm lượng loa",
            onclick: (e) => {
              if (e && typeof e.stopPropagation === "function") e.stopPropagation();
              S.cm.srcMenu = "";
              showUrlInputFor = "";
              S.cm.volPop = S.cm.volPop === "spk" ? "" : "spk";
              renderPanel();
            },
          }, svg(spkOn ? "speaker" : "speaker_off"), h("span", { class: "sr-only" }, spkOn ? "Loa đang bật" : "Loa đang tắt")),
          pickCaret("spk", "Chọn nguồn loa"),
          S.cm.volPop === "spk" ? buildVolPopover("spk") : null,
          S.cm.srcMenu === "spk" ? buildSrcMenu("spk") : null);

        tg.replaceChildren(h("div", {
          class: "zcall-bar zcall-cw-bar",
          role: "toolbar",
          "aria-label": "Điều khiển cuộc gọi",
          "data-mode": isVideo ? "video" : "voice",
        }, micGrp, midCtrl, spkGrp, h("button", {
          type: "button",
          class: "zcall-btn zcall-hang end",
          "data-ctrl": "hang",
          title: "Kết thúc cuộc gọi",
          "aria-label": "Kết thúc cuộc gọi",
          onclick: endCall,
        }, svg("hang"))));
      }
    } else {
      lastOpenTgSig = "";
      tg.replaceChildren();
    }

    acts.replaceChildren(...(incoming
      ? [h("button", { class: "cw-btn end", type: "button", onclick: rejectCall }, svg("hang"), h("span", {}, "Từ chối")), h("button", { class: "cw-btn ok", type: "button", disabled: a.answer_wait > 0, title: a.answer_wait > 0 ? "Đang nối relay, chờ một chút rồi nghe" : "", onclick: answerCall }, svg("phone"), h("span", {}, a.answer_wait > 0 ? "Đang nối relay…" : "Nghe"))]
      // Đã nối xong: nút kết thúc (chỉ biểu tượng) nằm TRONG thanh điều khiển ở trên — một bảng điều khiển duy nhất.
      : ready ? [] : [h("button", { class: "cw-btn end", type: "button", onclick: endCall }, svg("hang"), h("span", {}, "Kết thúc"))]));
    // nút Nghe chỉ bật khi đã đổ chuông đủ lâu (server báo answer_wait giây còn lại): tự hỏi lại trạng thái để nút bật đúng lúc
    if (incoming && a.answer_wait > 0 && !S.cm.waitT) S.cm.waitT = setTimeout(() => { S.cm.waitT = 0; loadCalls(); }, Math.max(300, Math.min(1500, a.answer_wait * 1000 + 100)));
  }
  function render() {
    if (S.docked) return;
    const a = S.call, cw = $("cw");
    if (!a) {
      clearTimeout(S.cm.pollT); S.cm.pollT = 0; clearTimeout(S.cm.waitT); S.cm.waitT = 0;
      S.cm.id = ""; S.cm.busy = ""; S.cm.loaded = false; S.cm.mic = S.cm.speaker = S.cm.video = false;
      S.cm.bmic = S.cm.bcam = S.cm.listen = false;
      S.cm.ffmpegMissing = false; S.cm.gain = { mic: 100, speaker: 100 };
      S.cm.volPop = ""; S.cm.srcMenu = ""; S.cm.src = defaultSrc();
      showUrlInputFor = "";
      closeVupCamDialog(null);
      resetVupState("");
      cw.dataset.state = "end"; $("cw-st").textContent = "Cuộc gọi đã kết thúc"; $("cw-tm").textContent = "";
      if ($("cw-wait") && $("cw-wait").classList) $("cw-wait").classList.remove("warn");
      stopVideo(); syncCwSelfVideo(); renderVideoUpgrade(null); renderPanel();
      if (!S.closing) { S.closing = true; S.closeT = setTimeout(() => { S.closeT = null; if (!S.call) try { window.close(); } catch (e) { /* không đóng được: để người dùng đóng */ } }, 2500); }
      return;
    }
    clearTimeout(S.closeT); S.closeT = null; S.closing = false;
    const answered = a.status === "answered" || !!a.answered_at, incoming = a.direction === "in" && a.status === "incoming" && !a.answered_at;
    cw.dataset.state = incoming ? "incoming" : answered ? "live" : "ringing";
    $("cw-nm").textContent = (a.type === "video" ? "Video · " : "") + peerName(a); document.title = peerName(a) + " — Ralo";
    $("cw-st").textContent = incoming ? (a.type === "video" ? "Cuộc gọi video đến…" : "Cuộc gọi đến…") : answered ? "Đang trong cuộc gọi" : "Đang đổ chuông…";
    const mc = a.media && a.media.counters;
    if (answered && isVideoCallActive(a, mc)) startVideo(a); else stopVideo();
    if (answered && S.vid && S.vid.id === String(a.call_id) && a.media && a.media.peer_video && typeof a.media.peer_video.on === "boolean" && typeof S.vid.setPeerVideo === "function") {
      S.vid.setPeerVideo(a.media.peer_video.on);
    }
    const callChanged = !S.cm.id || S.cm.id !== String(a.call_id);
    if (callChanged) {
      clearTimeout(S.cm.pollT); S.cm.pollT = 0; clearTimeout(S.cm.waitT); S.cm.waitT = 0;
      S.cm.id = String(a.call_id); S.cm.busy = ""; S.cm.mic = S.cm.speaker = S.cm.video = false;
      S.cm.bmic = S.cm.bcam = S.cm.listen = false;
      S.cm.ffmpegMissing = false; S.cm.gain = { mic: 100, speaker: 100 }; S.cm.loaded = false; S.cm.t0 = performance.now();
      S.cm.volPop = ""; S.cm.srcMenu = "";
      showUrlInputFor = "";
      closeVupCamDialog(null);
      if (S.vup.id !== String(a.call_id)) resetVupState(a.call_id);
      sendBridgeReady(S.cm.id);
    }
    syncWaitUi(a, answered, incoming);
    if (answered && !S.cm.loaded) refreshMedia();
    syncCwSelfVideo();
    renderVideoUpgrade(a);
    renderPanel();
  }
  async function loadCalls() {
    if (S.docked) return;
    try {
      const d = await api("/api/calls", "GET");
      if (d.error) return;
      S.call = d.active || null;
      render();
      if (S.call && !S.contactsLoaded && !S.friends.length && !S.groups.length) await loadContacts();
    } catch (e) { /* mạng: lần sau */ }
  }
  if ($("cw-vbox")) {
    $("cw-vbox").addEventListener("click", (e) => {
      const box = $("cw-vbox");
      if (box.classList.contains("swapped") && e && e.target && (e.target.id === "cw-vview" || e.target.id === "cw-wait" || (e.target.classList && e.target.classList.contains("vview-canvas")))) {
        box.classList.remove("swapped");
        return;
      }
      box.classList.toggle("fill");
    });
  }
  if ($("cw-self")) {
    const toggleSwap = (e) => {
      if (e && typeof e.stopPropagation === "function") e.stopPropagation();
      const box = $("cw-vbox");
      if (box && box.classList) box.classList.toggle("swapped");
    };
    $("cw-self").addEventListener("click", toggleSwap);
    $("cw-self").addEventListener("keydown", (e) => {
      if (e && (e.key === "Enter" || e.key === " ")) {
        if (typeof e.preventDefault === "function") e.preventDefault();
        toggleSwap(e);
      }
    });
  }
  if (typeof document !== "undefined" && typeof document.addEventListener === "function") {
    document.addEventListener("click", (e) => {
      if ((S.cm.volPop || S.cm.srcMenu) && !(e && e.target && typeof e.target.closest === "function" && e.target.closest(".zcall-grp"))) {
        S.cm.volPop = "";
        S.cm.srcMenu = "";
        showUrlInputFor = "";
        renderPanel();
      }
    });
    document.addEventListener("keydown", (e) => {
      if (e && e.key === "Escape" && (S.cm.volPop || S.cm.srcMenu)) {
        S.cm.volPop = "";
        S.cm.srcMenu = "";
        showUrlInputFor = "";
        renderPanel();
      }
    });
  }
  setInterval(() => { tickVideoUpgrade(); const a = S.call; if (a) { const since = (a.answered_at || a.started_at); $("cw-tm").textContent = (a.status === "answered" || a.answered_at) ? fmtDur(Date.now() / 1000 - since) : ""; } }, 1000);
  setInterval(noOverlap(loadCalls), 1500);
  setInterval(noOverlap(() => { const a = S.call; if (a && (a.status === "answered" || a.answered_at)) return refreshMedia(); }), 3000);
  if (typeof window !== "undefined" && typeof window.addEventListener === "function") {
    window.addEventListener("message", (e) => {
      if (!e || !e.data || typeof e.data !== "object") return;
      const selfOrigin = callWinOrigin();
      const fromOpener = !!(typeof window !== "undefined" && window.opener && e.source && e.source === window.opener);
      if (fromOpener) {
        if (e.origin && !isAllowedOpenerOrigin(e.origin)) return;
        if (e.origin) {
          bridgePeerOrigin = e.origin;
          bridgeTransport = "opener";
        }
      } else {
        if (selfOrigin && e.origin && e.origin !== selfOrigin) return;
        if (!e.source && typeof window !== "undefined" && window.opener && !window.opener.closed && e.origin === selfOrigin) {
          bridgePeerOrigin = e.origin;
          bridgeTransport = "opener";
        }
      }
      if (e.data.type === "ralo_callwin_hello") {
        if (e.data.cm) handleBridgeState(Object.assign({}, e.data, { type: "ralo_callwin_state" }));
        sendBridgeReady(e.data.call_id !== undefined ? e.data.call_id : undefined);
        return;
      }
      handleBridgeMessage(e.data);
    });
    window.addEventListener("storage", (e) => {
      if (!e || e.key !== CALLWIN_CMD_KEY || !e.newValue) return;
      try { handleDockClose(JSON.parse(e.newValue)); } catch (err) { /* ignore */ }
    });
    window.addEventListener("pagehide", notifyClosed);
    window.addEventListener("beforeunload", notifyClosed);
    window.addEventListener("unload", notifyClosed);
  }
  if (callWinBc && typeof callWinBc.addEventListener === "function") {
    callWinBc.addEventListener("message", (e) => {
      if (!bridgeTransport && e && e.data && e.data.type === "ralo_callwin_state") bridgeTransport = "bc";
      if (e && e.data) handleBridgeMessage(e.data);
    });
  }
  sendBridgeReady("");
  loadContacts(); loadCalls();
  if (typeof window.__CALL_TEST_HOOK__ === "function") window.__CALL_TEST_HOOK__({ S, withAcct, render, renderPanel, loadCalls, loadContacts, refreshMedia, toggleMedia, changeGain, setGain, endCall, answerCall, rejectCall, startVideo, stopVideo, isVideoCallActive, applyCm, isVideoFfmpegMissing, requestVideoUpgrade, respondVideoUpgrade, renderVideoUpgrade, handleDockClose, handleBridgeMessage, syncCwSelfVideo, sendBridgeCmd, sendBridgeReady, selectSource, loadHaDevices, MEDIA_ERR, FFMPEG_MISSING_MSG });   // chỉ để kiểm thử giao diện (jsdom)
})();
