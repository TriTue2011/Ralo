// Cửa sổ cuộc gọi TÁCH RỜI (/call): video đối tác + nút điều khiển, tự xếp lại theo kích cỡ cửa sổ (xem call.css). Chạy độc lập với trang chính:
// tự hỏi /api/calls, dùng cùng các API điều khiển (/api/call/media, /api/call/end ...) nên hai nơi luôn thấy cùng một cuộc gọi.
"use strict";
(function () {
  // Tick sau BỎ QUA nếu tick trước (yêu cầu mạng) chưa xong: mạng chậm không chất hàng chục yêu cầu treo (QUY-TAC-TAI-NGUYEN).
  const noOverlap = (fn) => { let since = 0, gen = 0; return () => { if (since && Date.now() - since < 30000) return undefined; const my = ++gen; since = Date.now(); const done = () => { if (gen === my) since = 0; }; let r; try { r = fn(); } catch (e) { done(); throw e; } return Promise.resolve(r).finally(done); }; };   // fetch ở trang này không có hạn chót: tick treo quá 30 s thì cho tick mới chạy (khỏi đứng mãi)
  const NS = "http://www.w3.org/2000/svg";
  const ICONS = {
    mic: '<rect x="9" y="3.5" width="6" height="11" rx="3"/><path d="M5.5 11.5a6.5 6.5 0 0 0 13 0M12 18v3"/>',
    speaker: '<path d="M4 9.5v5h3.5L12 18.5v-13L7.5 9.5zM15.5 9a4 4 0 0 1 0 6M18 6.5a8 8 0 0 1 0 11"/>',
    cam: '<rect x="3.5" y="6.5" width="12" height="11" rx="2.2"/><path d="m15.5 11 5-3v8l-5-3z"/>',
    hang: '<path d="M3 14c4.5-4 13.5-4 18 0l-1.5 3-4-1.2v-2.3a10 10 0 0 0-7 0v2.3L4.5 17z"/>',
    phone: '<path d="M5 4h4l2 5-2.5 1.5a11 11 0 0 0 5 5L15 13l5 2v4a2 2 0 0 1-2 2A16 16 0 0 1 3 6a2 2 0 0 1 2-2z"/>',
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
  const S = { account, call: null, friends: [], groups: [], contactsLoaded: false, cm: { mic: false, speaker: false, video: false, ffmpegMissing: false, busy: "", gain: { mic: 100, speaker: 100 } }, vup: { id: "", data: null, busy: false, notedKey: "" }, vid: null, closing: false, closeT: null, docked: false };
  const CALLWIN_CMD_KEY = "zalo-callwin-cmd", CALLWIN_CLOSED_KEY = "zalo-callwin-closed", CALLWIN_BC_NAME = "ralo-callwin";
  let callWinBc = null;
  if (typeof BroadcastChannel === "function") {
    try { callWinBc = new BroadcastChannel(CALLWIN_BC_NAME); } catch (e) { callWinBc = null; }
  }
  function callWinOrigin() {
    return typeof location !== "undefined" && location && typeof location.origin === "string" && location.origin && location.origin !== "null"
      ? location.origin
      : "";
  }
  function acctMatches(msgAcct) {
    const target = String(msgAcct || "").trim();
    return !target || !account || target === account;
  }
  let notifiedClosed = false;
  function notifyClosed() {
    if (notifiedClosed) return;
    notifiedClosed = true;
    const payload = { type: "ralo_callwin_closed", account, ts: Date.now() };
    const origin = callWinOrigin();
    try {
      if (origin && typeof window !== "undefined" && window.opener && !window.opener.closed && typeof window.opener.postMessage === "function") {
        window.opener.postMessage(payload, origin);
      }
    } catch (e) { /* ignore */ }
    try { localStorage.setItem(CALLWIN_CLOSED_KEY, JSON.stringify(payload)); } catch (e) { /* riêng tư */ }
    try { if (callWinBc) callWinBc.postMessage(payload); } catch (e) { /* ignore */ }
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
    if ($("cw-st")) $("cw-st").textContent = "Đã đưa cuộc gọi về cửa sổ chính";
    try { window.close(); } catch (e) { /* ignore */ }
    return true;
  }
  const MEDIA_ERR = { chua_co_camera: "chưa có camera — quy tắc (automation) của người này chưa chọn camera", chua_co_mic_url: "chưa có mic — quy tắc (automation) của người này chưa chọn mic", chua_co_speaker_url: "chưa có loa — quy tắc (automation) của người này chưa chọn loa", no_live_transport: "cuộc gọi chưa sẵn sàng", no_live_call: "không có cuộc gọi đang diễn ra", upgrade_video_unsupported: "Zalo không hỗ trợ chuyển cuộc gọi thoại sang video", video_ffmpeg_missing: FFMPEG_MISSING_MSG, khong_tim_thay_ffmpeg: FFMPEG_MISSING_MSG };
  const mediaErr = (e) => MEDIA_ERR[e] || e || "lỗi";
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
  function toast(msg, ms) { const t = $("cw-toast"); t.textContent = msg; t.hidden = false; clearTimeout(toastT); toastT = setTimeout(() => { t.hidden = true; }, ms || 4000); }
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

  // ---- hình đối tác: luồng liên tục, tự chuyển sang ảnh mới nhất nếu luồng không lên (proxy/tunnel gom bộ đệm) ----
  function clearImg(el) {
    el.onload = null; el.onerror = null;
    el.src = "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==";
    el.removeAttribute("src");
  }
  function isVideoCallActive(a, mc) {
    const counters = mc || (a && a.media && a.media.counters);
    return !!a && (a.type === "video" || !!(counters && counters.video_rx > 0) || !!(a.media && a.media.peer_video && a.media.peer_video.on));
  }
  function startVideo(a) {
    const id = String(a.call_id);
    if (S.vid && S.vid.id === id) return;
    const el = $("cw-vview"), box = $("cw-vbox"), enc = encodeURIComponent(a.call_id);
    if (S.vid) { clearTimeout(S.vid.timer); if (S.vid.probeTimer) { clearInterval(S.vid.probeTimer); S.vid.probeTimer = null; } S.vid.dead = true; clearImg(el); }
    const initPeerOn = (a.media && a.media.peer_video && typeof a.media.peer_video.on === "boolean") ? a.media.peer_video.on : null;
    const vv = S.vid = { id, mode: "stream", errors: 0, timer: null, probeTimer: null, peerVideoOn: initPeerOn, dead: false };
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
    vv.setPeerVideo = (on) => {
      if (!live() || typeof on !== "boolean" || on === vv.peerVideoOn) return;
      const prev = vv.peerVideoOn;
      vv.peerVideoOn = on;
      if (on === false) {
        clearTimeout(vv.timer); vv.timer = null;
        stopProbe();
        box.classList.remove("on");
        clearImg(el);
      } else if (prev === false && on === true) {
        vv.errors = 0;
        clearTimeout(vv.timer); vv.timer = null;
        if (vv.mode === "snap") snapLoop();
        else startStreamAttempt();
      }
    };
    if (vv.peerVideoOn !== false) startStreamAttempt();
  }
  function stopVideo() { if (S.vid) { clearTimeout(S.vid.timer); if (S.vid.probeTimer) { clearInterval(S.vid.probeTimer); S.vid.probeTimer = null; } S.vid.dead = true; S.vid = null; } const el = $("cw-vview"); el.hidden = true; clearImg(el); $("cw-vbox").classList.remove("on"); }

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
    if (r && typeof r === "object" && ("ffmpeg_missing" in r || "video_error" in r || "video" in r)) {
      S.cm.ffmpegMissing = !!(r.ffmpeg_missing || r.video_error === "video_ffmpeg_missing" || (r.video && r.video.error === "video_ffmpeg_missing"));
    }
    if (r.gain && typeof r.gain === "object") S.cm.gain = { mic: normGain(r.gain.mic), speaker: normGain(r.gain.speaker) };
    if (S.call && (S.call.status === "answered" || !!S.call.answered_at)) syncWaitUi(S.call, true, false);
    renderPanel();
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
    S.cm.busy = target; renderPanel();
    try {
      const endpoint = target === "video" ? "/api/call/video" : "/api/call/media";
      const r = await api(endpoint, "POST", { call_id: a.call_id, action: turnOn ? "start" : "stop", target });
      if (S.cm.id !== cid) return;
      if (r.error || r.ok === false) toast((turnOn ? "Không bật được " : "Không tắt được ") + ({ mic: "mic", speaker: "loa", video: "camera" })[target] + ": " + mediaErr(r.error), 6000);
      S.cm.busy = ""; if (!r.error && r.ok !== false) applyCm(r); else { renderPanel(); refreshMedia(); }
    } catch (e) { if (S.cm.id !== cid) return; S.cm.busy = ""; toast("Lỗi mạng khi điều khiển cuộc gọi", 4000); renderPanel(); }
  }
  let vupAutoRejKey = "";
  let vupCdEl = null;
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
    S.vup.busy = true;
    renderPanel();
    renderVideoUpgrade(a);
    try {
      const r = await api("/api/call/upgrade_video", "POST", { call_id: a.call_id, action: "request" });
      if (r && (r.error || r.ok === false)) {
        toast("Không xin chuyển sang video được: " + mediaErr(r.error || r.detail), 6000);
      } else if (S.call && String(S.call.call_id) === cid) {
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
    S.vup.busy = true;
    renderVideoUpgrade(a);
    try {
      const action = accept ? "accept" : "reject";
      const r = await api("/api/call/upgrade_video", "POST", { call_id: a.call_id, action });
      if (r && (r.error || r.ok === false)) {
        toast((accept ? "Không đồng ý bật video được: " : "Không từ chối bật video được: ") + mediaErr(r.error || r.detail), 6000);
      } else if (S.call && String(S.call.call_id) === cid) {
        const nextVu = { direction: prevDir, status: accept ? "accepted" : "rejected", requested_at: reqAt };
        S.vup = { id: cid, data: nextVu, busy: false, notedKey: S.vup.id === cid ? S.vup.notedKey : "" };
        if (accept) S.call.type = "video";
        if (!S.call.diag || typeof S.call.diag !== "object") S.call.diag = {};
        S.call.diag.video_upgrade = nextVu;
        if (accept) startVideo(S.call);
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
  async function endCall() { const a = S.call; if (!a) return; try { const r = await api("/api/call/end", "POST", { call_id: a.call_id }); if (r.error) toast("Lỗi kết thúc cuộc gọi: " + r.error, 5000); await loadCalls(); } catch (e) { toast("Lỗi mạng khi điều khiển cuộc gọi", 5000); } }
  async function answerCall() { const a = S.call; if (!a) return; try { const r = await api("/api/call/answer", "POST", { call_id: a.call_id }); if (r.error || r.ok === false) toast("Không nghe máy được: " + (r.error || r.detail || "không rõ"), 6000); await loadCalls(); } catch (e) { toast("Lỗi mạng khi điều khiển cuộc gọi", 5000); } }
  async function rejectCall() { const a = S.call; if (!a) return; try { const r = await api("/api/call/reject", "POST", { call_id: a.call_id }); if (r.error || r.ok === false) toast("Không từ chối được: " + (r.error || r.detail || "không rõ"), 6000); await loadCalls(); } catch (e) { toast("Lỗi mạng khi điều khiển cuộc gọi", 5000); } }

  // ---- vẽ ----
  function renderPanel() {
    const a = S.call, answered = !!a && (a.status === "answered" || !!a.answered_at);
    const tg = $("cw-toggles"), gn = $("cw-gains"), acts = $("cw-acts");
    if (!a) { tg.replaceChildren(); gn.replaceChildren(); acts.replaceChildren(); return; }
    const incoming = a.direction === "in" && a.status === "incoming" && !a.answered_at;
    const ready = answered && opsReady(a);
    const vu = getVideoUpgradeState(a);
    const vupPending = !!(vu && vu.status === "pending");
    if (answered && !ready && !S.cm.pollT) S.cm.pollT = setTimeout(() => { S.cm.pollT = 0; loadCalls(); }, 400);
    const vupBtn = (ready && a.type !== "video" && a.type !== "group")
      ? h("button", { class: "cw-tg cw-vup-btn", type: "button", "data-vup-act": "request", disabled: !!(S.vup.busy || vupPending), title: "Xin bên kia chuyển cuộc gọi thoại sang video", onclick: requestVideoUpgrade }, svg("cam"), h("span", {}, "Chuyển sang video"))
      : null;
    tg.replaceChildren(...(answered && !ready ? [h("div", { class: "ops-wait", role: "status" }, "Đang nối với Ralo, mic, loa, camera…")] : ready ? [["mic", "mic", "Mic"], ["speaker", "speaker", "Loa"], ["video", "cam", "Camera"]].map(([key, icon, label]) =>
      h("button", { class: "cw-tg" + (S.cm[key] ? " on" : ""), type: "button", "aria-pressed": S.cm[key] ? "true" : "false", disabled: !!S.cm.busy, title: label + (S.cm[key] ? " đang bật, bấm để tắt" : " đang tắt, bấm để bật"), onclick: () => toggleMedia(key) }, svg(icon), h("span", {}, label + (S.cm[key] ? " bật" : " tắt")))).concat(vupBtn ? [vupBtn] : []) : []));
    gn.replaceChildren(...(ready ? [["mic", "Mic"], ["speaker", "Loa"]].map(([key, label]) => {
      const g = (S.cm.gain && S.cm.gain[key]) ?? 100;
      return h("div", { class: "cw-gn" },
        h("button", { type: "button", "aria-label": "Giảm âm lượng " + label.toLowerCase(), disabled: g <= 0, onclick: () => changeGain(key, -10) }, "−"),
        h("span", { class: "gv" }, label + " " + g + "%"),
        h("button", { type: "button", "aria-label": "Tăng âm lượng " + label.toLowerCase(), disabled: g >= 300, onclick: () => changeGain(key, 10) }, "+"));
    }) : []));
    acts.replaceChildren(...(incoming
      ? [h("button", { class: "cw-btn end", type: "button", onclick: rejectCall }, svg("hang"), h("span", {}, "Từ chối")), h("button", { class: "cw-btn ok", type: "button", disabled: a.answer_wait > 0, title: a.answer_wait > 0 ? "Đang nối relay, chờ một chút rồi nghe" : "", onclick: answerCall }, svg("phone"), h("span", {}, a.answer_wait > 0 ? "Đang nối relay…" : "Nghe"))]
      : [h("button", { class: "cw-btn end", type: "button", onclick: endCall }, svg("hang"), h("span", {}, "Kết thúc"))]));
    // nút Nghe chỉ bật khi đã đổ chuông đủ lâu (server báo answer_wait giây còn lại): tự hỏi lại trạng thái để nút bật đúng lúc
    if (incoming && a.answer_wait > 0 && !S.cm.waitT) S.cm.waitT = setTimeout(() => { S.cm.waitT = 0; loadCalls(); }, Math.max(300, Math.min(1500, a.answer_wait * 1000 + 100)));
  }
  function render() {
    if (S.docked) return;
    const a = S.call, cw = $("cw");
    if (!a) {
      clearTimeout(S.cm.pollT); S.cm.pollT = 0; clearTimeout(S.cm.waitT); S.cm.waitT = 0;
      S.cm.id = ""; S.cm.busy = ""; S.cm.loaded = false; S.cm.mic = S.cm.speaker = S.cm.video = false; S.cm.ffmpegMissing = false; S.cm.gain = { mic: 100, speaker: 100 };
      resetVupState("");
      cw.dataset.state = "end"; $("cw-st").textContent = "Cuộc gọi đã kết thúc"; $("cw-tm").textContent = "";
      if ($("cw-wait") && $("cw-wait").classList) $("cw-wait").classList.remove("warn");
      stopVideo(); renderVideoUpgrade(null); renderPanel();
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
    if (!S.cm.id || S.cm.id !== String(a.call_id)) {
      clearTimeout(S.cm.pollT); S.cm.pollT = 0; clearTimeout(S.cm.waitT); S.cm.waitT = 0;
      S.cm.id = String(a.call_id); S.cm.busy = ""; S.cm.mic = S.cm.speaker = S.cm.video = false; S.cm.ffmpegMissing = false; S.cm.gain = { mic: 100, speaker: 100 }; S.cm.loaded = false; S.cm.t0 = performance.now();
      if (S.vup.id !== String(a.call_id)) resetVupState(a.call_id);
    }
    syncWaitUi(a, answered, incoming);
    if (answered && !S.cm.loaded) refreshMedia();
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
  $("cw-vbox").addEventListener("click", () => $("cw-vbox").classList.toggle("fill"));
  setInterval(() => { tickVideoUpgrade(); const a = S.call; if (a) { const since = (a.answered_at || a.started_at); $("cw-tm").textContent = (a.status === "answered" || a.answered_at) ? fmtDur(Date.now() / 1000 - since) : ""; } }, 1000);
  setInterval(noOverlap(loadCalls), 1500);
  setInterval(noOverlap(() => { const a = S.call; if (a && (a.status === "answered" || a.answered_at)) return refreshMedia(); }), 3000);
  if (typeof window !== "undefined" && typeof window.addEventListener === "function") {
    window.addEventListener("message", (e) => {
      if (!e || !e.data || typeof e.data !== "object") return;
      const origin = callWinOrigin();
      if (origin && e.origin && e.origin !== origin) return;
      handleDockClose(e.data);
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
      if (e && e.data) handleDockClose(e.data);
    });
  }
  loadContacts(); loadCalls();
  if (typeof window.__CALL_TEST_HOOK__ === "function") window.__CALL_TEST_HOOK__({ S, withAcct, render, loadCalls, loadContacts, peerName, toggleMedia, changeGain, endCall, answerCall, rejectCall, startVideo, stopVideo, isVideoCallActive, applyCm, isVideoFfmpegMissing, requestVideoUpgrade, respondVideoUpgrade, renderVideoUpgrade, handleDockClose, MEDIA_ERR, FFMPEG_MISSING_MSG });   // chỉ để kiểm thử giao diện (jsdom)
})();
