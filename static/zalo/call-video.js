// Cửa sổ video riêng trên macOS (/call-video): hiển thị song song hình đối tác + preview camera của mình (qua máy chủ, KHÔNG gọi getUserMedia).
(() => {
"use strict";

const $ = (id) => document.getElementById(id);
// Tick sau BỎ QUA nếu tick trước (yêu cầu mạng) chưa xong: mạng chậm không chất hàng chục yêu cầu treo (QUY-TAC-TAI-NGUYEN).
const noOverlap = (fn) => { let since = 0, gen = 0; return () => { if (since && Date.now() - since < 30000) return undefined; const my = ++gen; since = Date.now(); const done = () => { if (gen === my) since = 0; }; let r; try { r = fn(); } catch (e) { done(); throw e; } return Promise.resolve(r).finally(done); }; };   // fetch ở trang này không có hạn chót: tick treo quá 30 s thì cho tick mới chạy (khỏi đứng mãi)
const BLANK_GIF = "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==";
const CORNERS = ["tl", "tr", "bl", "br"];
const DRAG_THRESHOLD = 6;
const CONTROLS_HIDE_DELAY_MS = 3000;
const AUTO_DEVICE_LABEL = "Tự động (ưu tiên máy Mac, không có thì USB)";
const DEVICE_KINDS = ["mic", "cam", "spk"];
const TRANSPORT_LABELS = {
  builtin: "tích hợp",
  usb: "USB",
  bluetooth: "Bluetooth",
  external: "ngoài",
  virtual: "ảo",
};
const NAME_PLACEHOLDERS = new Set(["", "Tôi", "Người lạ", "Người dùng Ralo", "Nhóm Ralo", "Thành viên nhóm"]);

const rawParams = new URLSearchParams(typeof location !== "undefined" ? (location.search || "") : "");
const targetCallId = String(rawParams.get("call_id") || "");
const account = String(rawParams.get("account") || "");

if (rawParams.has("token") || rawParams.has("t")) {
  const clean = new URLSearchParams();
  if (targetCallId) clean.set("call_id", targetCallId);
  if (account) clean.set("account", account);
  const qs = clean.toString();
  const path = (typeof location !== "undefined" && location.pathname) ? location.pathname : "/call-video";
  const hash = (typeof location !== "undefined" && location.hash) ? location.hash : "";
  const nextUrl = path + (qs ? "?" + qs : "") + hash;
  try {
    if (typeof history !== "undefined" && typeof history.replaceState === "function") {
      history.replaceState(null, "", nextUrl);
    }
  } catch (e) { /* ignore */ }
}

const withAcct = (url) => {
  if (!account || typeof url !== "string" || !url.startsWith("/") || url.startsWith("//") || /[?&]account=/.test(url)) {
    return url;
  }
  return url + (url.includes("?") ? "&" : "?") + "account=" + encodeURIComponent(account);
};

function postIpc(payload) {
  try {
    if (typeof window !== "undefined" && window.ipc && typeof window.ipc.postMessage === "function") {
      window.ipc.postMessage(JSON.stringify(payload));
      return true;
    }
  } catch (e) { /* ignore */ }
  return false;
}

const S = {
  targetCallId,
  account,
  call: null,
  me: { id: account || "me", name: "Bạn", avatar: "" },
  friends: [],
  groups: [],
  contactsLoaded: false,
  swapped: false,
  corner: "br",
  expanded: false,
  remote: null,
  self: null,
  selfCamOn: false,
  lastMediaVideo: false,
  ended: false,
  docked: false,
  closeTimer: null,
  timerTickId: null,
  pollTimerId: null,
  controlsVisible: true,
  controlsHover: false,
  hideControlsTimer: null,
  openMenu: "",
  volDebounceTimer: null,
  ctrl: {
    synced: false,
    mic: false,
    cam: false,
    speaker: false,
    volume: 100,
    busy: "",
    canSelectSpeaker: null,
    selected: { mic: "", cam: "", spk: "" },
    devices: { mic: [], cam: [], spk: [] },
  },
  _suppressClick: false,
  _dragCleanup: null,
  vupBusy: false,
  vupAutoRejKey: "",
  vupLocalStatus: null,
  vupRenderSig: "",
  vupError: null,
};

function setCssVar(el, name, val) {
  if (!el || !el.style) return;
  if (typeof el.style.setProperty === "function") el.style.setProperty(name, val);
  else el.style[name] = val;
}

function safeUrl(u) {
  const s = String(u || "").trim();
  if (!s) return "";
  if (s.startsWith("/") && !s.startsWith("//")) return s;
  if (/^https?:\/\//i.test(s) || /^data:image\/(png|jpe?g|gif|webp);base64,/i.test(s)) return s;
  return "";
}

function initials(name) {
  const w = String(name || "").trim().split(/\s+/).filter(Boolean);
  if (!w.length) return "?";
  return ((w[0][0] || "") + (w.length > 1 ? w[w.length - 1][0] : "")).toUpperCase();
}

function hue(id) {
  let x = 0;
  for (const c of String(id || "")) x = (x * 31 + c.charCodeAt(0)) % 360;
  return x;
}

function fmtDur(s) {
  const sec = Math.max(0, Math.floor(Number(s) || 0));
  const m = Math.floor(sec / 60);
  return String(m).padStart(2, "0") + ":" + String(sec % 60).padStart(2, "0");
}

function isRealName(v, id) {
  const s = String(v == null ? "" : v).trim();
  return !!s && s !== String(id || "") && !NAME_PLACEHOLDERS.has(s);
}

function contactName(a) {
  const tid = String((a && a.thread_id) || "");
  const list = a && a.type === "group" ? S.groups : S.friends;
  const hit = (list || []).find((r) => String(r.id) === tid);
  return (hit && isRealName(hit.name, tid)) ? String(hit.name).trim() : "";
}

function peerName(a) {
  const tid = String((a && a.thread_id) || "");
  if (a && isRealName(a.peer, tid)) return String(a.peer).trim();
  const fromContacts = contactName(a);
  if (fromContacts) return fromContacts;
  if (a && isRealName(a.name, tid)) return String(a.name).trim();
  return a && a.type === "group" ? "Nhóm Ralo" : "Cuộc gọi video";
}

const FFMPEG_MISSING_MSG = "Thiếu ffmpeg — không gửi/nhận được hình";

function isVideoCallActive(a) {
  const mc = a && a.media && a.media.counters;
  return !!a && (a.type === "video" || !!(mc && mc.video_rx > 0) || !!(a.media && a.media.peer_video && a.media.peer_video.on));
}

function isVideoFfmpegMissing(a) {
  return !!(
    a && (
      (a.media && (a.media.ffmpeg_missing || a.media.video_error === "video_ffmpeg_missing" || (a.media.video && a.media.video.error === "video_ffmpeg_missing")))
      || (a.diag && a.diag.video_ffmpeg_missing)
    )
  );
}

function renderSelfAvatar() {
  const av = $("cv-self-av");
  if (!av) return;
  setCssVar(av, "--h", String(hue(S.me.id)));
  const src = safeUrl(S.me.avatar);
  if (src) {
    const img = document.createElement("img");
    img.src = src;
    img.alt = "";
    img.addEventListener("error", () => {
      if (typeof img.remove === "function") img.remove();
      av.textContent = initials(S.me.name);
    });
    if (typeof av.replaceChildren === "function") av.replaceChildren(img);
    else { av.textContent = ""; av.appendChild(img); }
  } else {
    if (typeof av.replaceChildren === "function") av.replaceChildren();
    av.textContent = initials(S.me.name);
  }
}

async function api(path, method, body) {
  const init = method === "POST"
    ? { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body || {}), credentials: "same-origin" }
    : { credentials: "same-origin" };
  const r = await fetch(withAcct(path), init);
  if (r.status === 401) return { error: "chua_dang_nhap", status: 401 };
  try {
    return await r.json();
  } catch (e) {
    return { error: "HTTP " + r.status, status: r.status };
  }
}

async function loadStatus() {
  const [stRes, profRes] = await Promise.all([
    api("/api/status").catch(() => null),
    api("/api/svc/get_my_profile", "POST", {}).catch(() => null),
  ]);
  let uid = String(account || S.me.id || "me");
  let name = S.me.name || "Bạn";
  let avatar = S.me.avatar || "";
  if (stRes && !stRes.error) {
    uid = String(stRes.uid || uid);
    name = stRes.name || stRes.displayName || stRes.dName || stRes.zaloName || (stRes.me && stRes.me.name) || name;
    avatar = stRes.avatar || stRes.avt || stRes.fullAvt || (stRes.me && stRes.me.avatar) || avatar;
  }
  if (profRes && !profRes.error) {
    const raw = profRes.data || profRes;
    const prof = (raw && raw.profile) || raw;
    if (prof && typeof prof === "object") {
      name = prof.displayName || prof.dName || prof.zaloName || prof.name || name;
      avatar = prof.avatar || prof.avt || prof.fullAvt || avatar;
    }
  }
  S.me = { id: uid, name, avatar };
  renderSelfAvatar();
}

let contactsInFlight = null;
async function loadContacts() {
  if (contactsInFlight) return contactsInFlight;
  contactsInFlight = (async () => {
    try {
      const d = await api("/api/contacts");
      if (d && !d.error) {
        S.contactsLoaded = true;
        S.friends = (d.friends && d.friends.rows) || [];
        S.groups = (d.groups && d.groups.rows) || [];
        if (S.call) {
          const name = peerName(S.call);
          const nm = $("cv-nm");
          if (nm) nm.textContent = name;
          if (typeof document !== "undefined") document.title = name + " — Ralo";
        }
      }
    } catch (e) { /* ignore */ }
    finally { contactsInFlight = null; }
  })();
  return contactsInFlight;
}

function clearImg(el) {
  if (!el) return;
  el.onload = null;
  el.onerror = null;
  el.src = BLANK_GIF;
  if (typeof el.removeAttribute === "function") el.removeAttribute("src");
  else el.src = "";
}

function startRemoteVideo(a) {
  const id = String(a.call_id);
  if (S.remote && S.remote.id === id) return;
  stopRemoteVideo();
  const el = $("cv-remote"), box = $("cv-box"), stage = $("cv-stage");
  if (!el || !box) return;
  const enc = encodeURIComponent(a.call_id);
  const streamUrl = () => withAcct("/api/call/video/view?call_id=" + enc + "&t=" + Date.now());
  const snapUrl = () => withAcct("/api/call/video/snapshot?call_id=" + enc + "&t=" + Date.now());
  const initPeerOn = (a.media && a.media.peer_video && typeof a.media.peer_video.on === "boolean") ? a.media.peer_video.on : null;

  const rv = S.remote = { id, mode: "stream", errors: 0, timer: null, probeTimer: null, wsHandle: null, peerVideoOn: initPeerOn, dead: false };
  box.classList.remove("on");
  if (stage) stage.dataset.state = "wait";
  const live = () => S.remote === rv && !rv.dead;
  const stopProbe = () => {
    if (rv.probeTimer) {
      clearInterval(rv.probeTimer);
      rv.probeTimer = null;
    }
  };
  const markReady = () => {
    if (!live() || rv.peerVideoOn === false) return;
    clearTimeout(rv.timer);
    stopProbe();
    box.classList.add("on");
    if (stage) stage.dataset.state = "live";
  };
  const startProbe = () => {
    stopProbe();
    rv.probeTimer = setInterval(() => {
      if (!live() || rv.mode !== "stream" || rv.peerVideoOn === false) return stopProbe();
      if (el.naturalWidth > 0 && el.naturalHeight > 0) markReady();
    }, 250);
  };

  const snapLoop = () => {
    if (!live() || rv.mode !== "snap" || rv.peerVideoOn === false) return;
    const img = new Image();
    img.onload = () => {
      if (!live() || rv.peerVideoOn === false) return;
      el.src = img.src;
      box.classList.add("on");
      if (stage) stage.dataset.state = "live";
      rv.timer = setTimeout(snapLoop, 250);
    };
    img.onerror = () => {
      if (!live() || rv.peerVideoOn === false) return;
      rv.timer = setTimeout(snapLoop, 700);
    };
    img.src = snapUrl();
  };

  rv.fallback = () => {
    if (!live() || rv.mode === "snap") return;
    rv.mode = "snap";
    clearTimeout(rv.timer);
    stopProbe();
    clearImg(el);
    if (rv.peerVideoOn !== false) snapLoop();
  };

  const bindStreamHandlers = () => {
    el.onload = () => {
      if (!live()) return;
      if (rv.mode === "stream") markReady();
    };

    el.onerror = () => {
      if (!live() || rv.mode !== "stream" || rv.peerVideoOn === false) return;
      stopProbe();
      box.classList.remove("on");
      if (stage) stage.dataset.state = "wait";
      rv.errors++;
      if (rv.errors >= 2) return rv.fallback();
      clearTimeout(rv.timer);
      rv.timer = setTimeout(() => {
        if (!live() || rv.mode !== "stream" || rv.peerVideoOn === false) return;
        startStreamAttempt();
      }, 3000);
    };
  };

  const startStreamAttempt = () => {
    if (!live() || rv.mode !== "stream" || rv.peerVideoOn === false) return;
    bindStreamHandlers();
    el.src = streamUrl();
    startProbe();
    clearTimeout(rv.timer);
    rv.timer = setTimeout(() => {
      if (live() && rv.peerVideoOn !== false && !box.classList.contains("on")) rv.fallback();
    }, 6000);
  };

  const startWsOrStream = () => {
    if (!live() || rv.peerVideoOn === false) return;
    if (typeof VideoWs !== "undefined" && VideoWs.supported()) {
      rv.mode = "ws";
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
          rv.wsHandle = null;
          rv.mode = "stream";
          rv.errors = 0;
          if (rv.peerVideoOn !== false) startStreamAttempt();
        },
      });
      if (!fellBack) rv.wsHandle = handle;
      if (handle && handle.canvas) bindPipInteraction(handle.canvas, () => S.swapped);
      if (!handle && !fellBack) {
        rv.mode = "stream";
        startStreamAttempt();
      }
      return;
    }
    rv.mode = "stream";
    startStreamAttempt();
  };

  rv.setPeerVideo = (on) => {
    if (!live() || typeof on !== "boolean" || on === rv.peerVideoOn) return;
    const prev = rv.peerVideoOn;
    rv.peerVideoOn = on;
    if (on === false) {
      clearTimeout(rv.timer);
      rv.timer = null;
      stopProbe();
      box.classList.remove("on");
      if (stage) stage.dataset.state = "wait";
      if (rv.mode === "ws" && rv.wsHandle) rv.wsHandle.pause();
      else clearImg(el);
    } else if (prev === false && on === true) {
      rv.errors = 0;
      clearTimeout(rv.timer);
      rv.timer = null;
      if (rv.mode === "ws") {
        if (rv.wsHandle) rv.wsHandle.resume();
        else startWsOrStream();
      } else if (rv.mode === "snap") snapLoop();
      else startStreamAttempt();
    }
  };

  if (rv.peerVideoOn !== false) startWsOrStream();
}

function stopRemoteVideo() {
  if (S.remote) {
    clearTimeout(S.remote.timer);
    if (S.remote.probeTimer) {
      clearInterval(S.remote.probeTimer);
      S.remote.probeTimer = null;
    }
    if (S.remote.wsHandle) {
      try { S.remote.wsHandle.stop(); } catch (e) { /* ignore */ }
      S.remote.wsHandle = null;
    }
    S.remote.dead = true;
    S.remote = null;
  }
  const el = $("cv-remote"), box = $("cv-box");
  if (el) clearImg(el);
  if (box) box.classList.remove("on");
}

function setSelfCamOn(on) {
  const selfBox = $("cv-self"), selfImg = $("cv-self-img"), selfOff = $("cv-self-off");
  S.selfCamOn = !!on;
  if (selfBox) {
    selfBox.classList.toggle("cam-on", S.selfCamOn);
    selfBox.classList.toggle("cam-off", !S.selfCamOn);
    if (selfBox.dataset) selfBox.dataset.cam = S.selfCamOn ? "on" : "off";
  }
  if (selfImg) selfImg.hidden = !S.selfCamOn;
  if (selfOff) selfOff.hidden = S.selfCamOn;
}

function startSelfVideo(a) {
  const id = String(a.call_id);
  if (S.self && S.self.id === id) return;
  stopSelfVideo();
  const selfImg = $("cv-self-img");
  if (!selfImg) return;
  const enc = encodeURIComponent(a.call_id);
  const streamUrl = () => withAcct("/api/call/video/self/view?call_id=" + enc + "&t=" + Date.now());
  const snapUrl = () => withAcct("/api/call/video/self/snapshot?call_id=" + enc + "&t=" + Date.now());

  const sv = S.self = { id, mode: "stream", errors: 0, timer: null, snapSeq: 0, dead: false, fallback: null, retryNow: null };
  setSelfCamOn(false);
  const live = () => S.self === sv && !sv.dead;

  const snapLoop = () => {
    if (!live() || sv.mode !== "snap") return;
    const seq = ++sv.snapSeq;
    const img = new Image();
    img.onload = () => {
      if (!live() || sv.mode !== "snap" || seq !== sv.snapSeq) return;
      selfImg.src = img.src;
      setSelfCamOn(true);
      sv.timer = setTimeout(snapLoop, 250);
    };
    img.onerror = () => {
      if (!live() || sv.mode !== "snap" || seq !== sv.snapSeq) return;
      setSelfCamOn(false);
      sv.timer = setTimeout(snapLoop, 1200);
    };
    img.src = snapUrl();
  };

  sv.fallback = () => {
    if (!live() || sv.mode === "snap") return;
    sv.mode = "snap";
    sv.snapSeq++;
    clearTimeout(sv.timer);
    clearImg(selfImg);
    setSelfCamOn(false);
    snapLoop();
  };

  sv.retryNow = () => {
    if (!live()) return;
    clearTimeout(sv.timer);
    sv.timer = null;
    if (sv.mode === "snap") {
      snapLoop();
    } else {
      selfImg.src = streamUrl();
      sv.timer = setTimeout(() => {
        if (live() && !S.selfCamOn) sv.fallback();
      }, 6000);
    }
  };

  const bindStreamHandlers = () => {
    selfImg.onload = () => {
      if (!live()) return;
      if (sv.mode === "stream") {
        clearTimeout(sv.timer);
        setSelfCamOn(true);
      }
    };
    selfImg.onerror = () => {
      if (!live() || sv.mode !== "stream") return;
      setSelfCamOn(false);
      sv.errors++;
      if (sv.errors >= 2) return sv.fallback();
      clearTimeout(sv.timer);
      sv.timer = setTimeout(() => {
        if (!live() || sv.mode !== "stream") return;
        selfImg.src = streamUrl();
        sv.timer = setTimeout(() => {
          if (live() && !S.selfCamOn) sv.fallback();
        }, 6000);
      }, 1200);
    };
  };

  bindStreamHandlers();
  selfImg.src = streamUrl();
  sv.timer = setTimeout(() => {
    if (live() && !S.selfCamOn) sv.fallback();
  }, 6000);
}

function stopSelfVideo() {
  if (S.self) {
    clearTimeout(S.self.timer);
    S.self.dead = true;
    S.self = null;
  }
  clearImg($("cv-self-img"));
  setSelfCamOn(false);
}

function setPipCorner(corner) {
  if (!CORNERS.includes(corner)) return;
  S.corner = corner;
  const box = $("cv-box"), selfBox = $("cv-self");
  if (box && box.dataset) box.dataset.corner = corner;
  if (selfBox && selfBox.dataset) selfBox.dataset.corner = corner;
}

function setPipNodeState(node, active, activeLabel, inactiveLabel) {
  if (!node) return;
  if (active) {
    if (typeof node.setAttribute === "function") {
      node.setAttribute("role", "button");
      node.setAttribute("tabindex", "0");
      node.setAttribute("aria-label", activeLabel);
    }
    node.title = "Bấm để đổi chỗ · Kéo để chuyển góc";
  } else {
    if (typeof node.removeAttribute === "function") {
      node.removeAttribute("role");
      node.removeAttribute("tabindex");
      if (!inactiveLabel) node.removeAttribute("aria-label");
    }
    if (inactiveLabel && typeof node.setAttribute === "function") node.setAttribute("aria-label", inactiveLabel);
    node.title = "";
  }
}

function setVideoSwap(swapped) {
  S.swapped = !!swapped;
  const box = $("cv-box"), selfBox = $("cv-self"), remoteImg = $("cv-remote"), waitEl = $("cv-wait"), btnSwap = $("cv-swap");
  if (box) {
    box.classList.toggle("swapped", S.swapped);
    if (box.dataset) box.dataset.swap = S.swapped ? "1" : "0";
  }
  if (btnSwap && typeof btnSwap.setAttribute === "function") {
    btnSwap.setAttribute("aria-pressed", S.swapped ? "true" : "false");
  }
  setPipNodeState(selfBox, !S.swapped, "Camera của bạn — bấm để đổi chỗ, kéo để chuyển góc", "Camera của bạn");
  setPipNodeState(remoteImg, S.swapped, "Hình bên kia — bấm để đổi chỗ, kéo để chuyển góc", "");
  setPipNodeState(waitEl, S.swapped, "Hình bên kia — bấm để đổi chỗ, kéo để chuyển góc", "");
}

function bindPipInteraction(targetEl, isActivePip) {
  if (!targetEl) return;
  targetEl.addEventListener("pointerdown", (e) => {
    if (!isActivePip()) return;
    if (e.button !== undefined && e.button !== 0) return;
    if (typeof e.stopPropagation === "function") e.stopPropagation();
    S._suppressClick = false;
    if (typeof S._dragCleanup === "function") { S._dragCleanup(); S._dragCleanup = null; }
    const box = $("cv-box");
    const startX = Number(e.clientX || 0), startY = Number(e.clientY || 0);
    let lastX = startX, lastY = startY, moved = false;
    const boxRect = box && typeof box.getBoundingClientRect === "function" ? box.getBoundingClientRect() : null;
    const pipRect = typeof targetEl.getBoundingClientRect === "function" ? targetEl.getBoundingClientRect() : null;
    const onMove = (ev) => {
      const x = Number(ev.clientX || 0), y = Number(ev.clientY || 0);
      lastX = x; lastY = y;
      let dx = x - startX, dy = y - startY;
      if (!moved && Math.hypot(dx, dy) < DRAG_THRESHOLD) return;
      moved = true;
      if (box) box.classList.add("vv-dragging");
      if (boxRect && pipRect && boxRect.width > 0 && boxRect.height > 0 && pipRect.width > 0 && pipRect.height > 0) {
        dx = Math.max(boxRect.left - pipRect.left, Math.min(boxRect.right - pipRect.right, dx));
        dy = Math.max(boxRect.top - pipRect.top, Math.min(boxRect.bottom - pipRect.bottom, dy));
      }
      setCssVar(box, "--pip-dx", Math.round(dx) + "px");
      setCssVar(box, "--pip-dy", Math.round(dy) + "px");
    };
    const finishDrag = (ev) => {
      if (typeof S._dragCleanup === "function") S._dragCleanup();
      if (box) box.classList.remove("vv-dragging");
      setCssVar(box, "--pip-dx", "0px");
      setCssVar(box, "--pip-dy", "0px");
      if (moved) {
        const endX = ev && typeof ev.clientX === "number" ? ev.clientX : lastX;
        const endY = ev && typeof ev.clientY === "number" ? ev.clientY : lastY;
        const dx = endX - startX, dy = endY - startY;
        const bRect = (box && typeof box.getBoundingClientRect === "function" ? box.getBoundingClientRect() : null) || boxRect;
        const pRect = (typeof targetEl.getBoundingClientRect === "function" ? targetEl.getBoundingClientRect() : null) || pipRect;
        if (bRect && bRect.width > 0 && bRect.height > 0) {
          let cx, cy;
          if (pRect && pRect.width > 0 && pRect.height > 0) {
            cx = (pRect.left + dx + pRect.width / 2) - bRect.left;
            cy = (pRect.top + dy + pRect.height / 2) - bRect.top;
          } else {
            cx = endX - bRect.left;
            cy = endY - bRect.top;
          }
          const corner = (cy < bRect.height / 2 ? "t" : "b") + (cx < bRect.width / 2 ? "l" : "r");
          setPipCorner(corner);
        }
        S._suppressClick = true;
        setTimeout(() => { S._suppressClick = false; }, 0);
      }
    };
    const cleanup = () => {
      if (typeof document.removeEventListener === "function") {
        document.removeEventListener("pointermove", onMove, true);
        document.removeEventListener("pointerup", finishDrag, true);
        document.removeEventListener("pointercancel", finishDrag, true);
      }
      if (S._dragCleanup === cleanup) S._dragCleanup = null;
    };
    S._dragCleanup = cleanup;
    if (typeof document.addEventListener === "function") {
      document.addEventListener("pointermove", onMove, true);
      document.addEventListener("pointerup", finishDrag, true);
      document.addEventListener("pointercancel", finishDrag, true);
    }
  });
  targetEl.addEventListener("click", (e) => {
    if (!isActivePip()) return;
    if (typeof e.stopPropagation === "function") e.stopPropagation();
    if (S._suppressClick) { S._suppressClick = false; return; }
    setVideoSwap(!S.swapped);
  });
  targetEl.addEventListener("keydown", (e) => {
    if (!isActivePip()) return;
    if (e.key === "Enter" || e.key === " ") {
      if (typeof e.preventDefault === "function") e.preventDefault();
      if (typeof e.stopPropagation === "function") e.stopPropagation();
      setVideoSwap(!S.swapped);
    }
  });
}

function getFullscreenEl() {
  return document.fullscreenElement || document.webkitFullscreenElement || null;
}

function isFullscreen() {
  const fsEl = getFullscreenEl();
  const box = $("cv-box"), stage = $("cv-stage");
  return !!(fsEl && (fsEl === box || fsEl === stage || fsEl === document.documentElement));
}

function clampVolume(v) {
  const n = Number(v);
  if (!Number.isFinite(n)) return 100;
  return Math.max(0, Math.min(300, Math.round(n)));
}

function hasSetSinkId() {
  return (typeof AudioContext === "function" && AudioContext.prototype && "setSinkId" in AudioContext.prototype) ||
    (typeof webkitAudioContext === "function" && webkitAudioContext.prototype && "setSinkId" in webkitAudioContext.prototype) ||
    (typeof HTMLMediaElement === "function" && HTMLMediaElement.prototype && "setSinkId" in HTMLMediaElement.prototype) ||
    (typeof Audio === "function" && Audio.prototype && "setSinkId" in Audio.prototype);
}

function canShowSpeakerPicker() {
  return S.ctrl.canSelectSpeaker !== null ? (!!S.ctrl.canSelectSpeaker && hasSetSinkId()) : hasSetSinkId();
}

function hasAncestorClass(el, cls) {
  let cur = el;
  while (cur) {
    if (cur.classList && typeof cur.classList.contains === "function" && cur.classList.contains(cls)) {
      return true;
    }
    cur = cur.parentElement || cur.parentNode || null;
  }
  return false;
}

function sendControl(payload) {
  const msg = Object.assign({ type: "call_control" }, payload || {});
  const sent = postIpc(msg);
  if (!sent && msg.action === "hangup" && S.call && S.call.call_id) {
    api("/api/call/end", "POST", { call_id: S.call.call_id }).then(() => loadCalls()).catch(() => {});
  }
  return sent;
}

function syncFsButton() {
  const btnFs = $("cv-fs");
  if (!btnFs) return;
  const fs = isFullscreen() || S.expanded;
  const label = fs ? "Thu nhỏ toàn màn hình" : "Toàn màn hình";
  if (typeof btnFs.setAttribute === "function") {
    btnFs.setAttribute("aria-pressed", fs ? "true" : "false");
    btnFs.setAttribute("aria-label", label);
  }
  btnFs.title = label;
  if (typeof btnFs.querySelector === "function") {
    const icOn = btnFs.querySelector(".ic-on");
    const icOff = btnFs.querySelector(".ic-off");
    if (icOn) icOn.hidden = fs;
    if (icOff) icOff.hidden = !fs;
  }
}

function syncZoomUi() {
  const box = $("cv-box"), stage = $("cv-stage"), btnFit = $("cv-fit");
  const isFill = !!(box && box.classList.contains("fill"));
  if (btnFit && typeof btnFit.setAttribute === "function") {
    btnFit.setAttribute("aria-pressed", isFill ? "true" : "false");
    btnFit.setAttribute("aria-label", isFill ? "Vừa khung" : "Phủ đầy khung");
    btnFit.title = isFill ? "Vừa khung" : "Phủ đầy khung";
  }
  if (stage) stage.classList.toggle("cv-expanded", S.expanded && !isFullscreen());
  if (box) {
    box.classList.toggle("cv-expanded", S.expanded && !isFullscreen());
    box.classList.toggle("vv-fullscreen", isFullscreen());
  }
  syncFsButton();
}

function syncToggleButton(id, on, onLabel, offLabel) {
  const btn = $(id);
  if (!btn) return;
  const active = !!on;
  const label = active ? onLabel : offLabel;
  if (btn.classList && typeof btn.classList.toggle === "function") {
    btn.classList.toggle("on", active);
    btn.classList.toggle("off", !active);
  }
  if (btn.dataset) btn.dataset.state = active ? "on" : "off";
  if (typeof btn.setAttribute === "function") {
    btn.setAttribute("aria-pressed", active ? "true" : "false");
    btn.setAttribute("aria-label", label);
  }
  btn.title = label;
  btn.disabled = !!S.ctrl.busy;
  if (typeof btn.querySelector === "function") {
    const icOn = btn.querySelector(".ic-on");
    const icOff = btn.querySelector(".ic-off");
    if (icOn) icOn.hidden = !active;
    if (icOff) icOff.hidden = active;
  }
}

function closeDeviceMenu() {
  for (const kind of DEVICE_KINDS) {
    const menu = $("cv-" + kind + "-menu");
    if (menu) menu.hidden = true;
    const pick = $("cv-" + kind + "-pick");
    if (pick && typeof pick.setAttribute === "function") {
      pick.setAttribute("aria-expanded", "false");
    }
  }
  S.openMenu = "";
}

function formatDeviceItem(d) {
  let rawId = "";
  if (d && d.id != null) rawId = d.id;
  else if (d && d.deviceId != null) rawId = d.deviceId;
  const id = String(rawId);
  const label = String(d && (d.label || d.name || id) || "Thiết bị");
  const tr = String(d && d.transport || "").toLowerCase();
  const tag = TRANSPORT_LABELS[tr] || "";
  const displayLabel = tag ? label + " (" + tag + ")" : label;
  return { id, label, displayLabel };
}

function renderDeviceMenu(kind) {
  if (!DEVICE_KINDS.includes(kind)) return;
  if (kind === "spk" && !canShowSpeakerPicker()) {
    closeDeviceMenu();
    return;
  }
  const menu = $("cv-" + kind + "-menu");
  if (!menu) return;
  const list = Array.isArray(S.ctrl.devices && S.ctrl.devices[kind]) ? S.ctrl.devices[kind] : [];
  const items = [{ id: "", label: AUTO_DEVICE_LABEL, displayLabel: AUTO_DEVICE_LABEL }];
  for (const d of list) {
    items.push(formatDeviceItem(d));
  }
  const selectedId = String((S.ctrl.selected && S.ctrl.selected[kind]) || "");
  const buttons = items.map((item) => {
    const isActive = item.id === selectedId;
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "zcall-menu-item" + (isActive ? " active" : "");
    if (typeof btn.setAttribute === "function") {
      btn.setAttribute("role", "menuitemradio");
      btn.setAttribute("aria-checked", isActive ? "true" : "false");
    }
    btn.textContent = (isActive ? "✓ " : "") + item.displayLabel;
    btn.addEventListener("click", (e) => {
      if (e && typeof e.stopPropagation === "function") e.stopPropagation();
      closeDeviceMenu();
      sendControl({ action: "select_device", kind, device_id: item.id, label: item.label });
      showControls();
    });
    return btn;
  });
  if (typeof menu.replaceChildren === "function") {
    menu.replaceChildren(...buttons);
  } else {
    menu.textContent = "";
    for (const b of buttons) menu.appendChild(b);
  }
}

function toggleDeviceMenu(kind) {
  if (!DEVICE_KINDS.includes(kind)) return;
  if (kind === "spk" && !canShowSpeakerPicker()) {
    closeDeviceMenu();
    return;
  }
  if (S.openMenu === kind) {
    closeDeviceMenu();
    showControls();
    return;
  }
  closeDeviceMenu();
  resetControlsVisibility();
  S.openMenu = kind;
  const menu = $("cv-" + kind + "-menu");
  const pick = $("cv-" + kind + "-pick");
  if (menu) menu.hidden = false;
  if (pick && typeof pick.setAttribute === "function") {
    pick.setAttribute("aria-expanded", "true");
  }
  clearTimeout(S.hideControlsTimer);
  S.hideControlsTimer = null;
  renderDeviceMenu(kind);
  sendControl({ action: "refresh_devices" });
}

function syncControlsUi() {
  const vol = clampVolume(S.ctrl.volume);
  S.ctrl.volume = vol;
  syncToggleButton("cv-mic", !!S.ctrl.mic, "Tắt micro", "Bật micro");
  syncToggleButton("cv-cam", !!S.ctrl.cam, "Tắt camera", "Bật camera");
  syncToggleButton("cv-spk", !!(S.ctrl.speaker && vol > 0), "Tắt loa", "Bật loa");

  const volEl = $("cv-vol");
  if (volEl) {
    volEl.value = String(vol);
    volEl.title = "Âm lượng loa: " + vol + "%";
  }

  const spkPick = $("cv-spk-pick");
  const showSpkPick = canShowSpeakerPicker();
  if (spkPick) spkPick.hidden = !showSpkPick;
  if (!showSpkPick && S.openMenu === "spk") closeDeviceMenu();

  syncFsButton();
}

function applyControlState(next) {
  if (!next || typeof next !== "object") return;
  if ("mic" in next) S.ctrl.mic = !!next.mic;
  if ("cam" in next) S.ctrl.cam = !!next.cam;
  else if ("video" in next) S.ctrl.cam = !!next.video;
  if ("speaker" in next) S.ctrl.speaker = !!next.speaker;
  if (next.volume !== undefined && next.volume !== null && Number.isFinite(Number(next.volume))) {
    S.ctrl.volume = clampVolume(next.volume);
  }
  if ("busy" in next) S.ctrl.busy = next.busy ? String(next.busy) : "";
  if (typeof next.can_select_speaker === "boolean") S.ctrl.canSelectSpeaker = next.can_select_speaker;
  if (next.selected && typeof next.selected === "object") {
    for (const k of DEVICE_KINDS) {
      if (k in next.selected) S.ctrl.selected[k] = next.selected[k] == null ? "" : String(next.selected[k]);
    }
  }
  if (next.devices && typeof next.devices === "object") {
    for (const k of DEVICE_KINDS) {
      if (Array.isArray(next.devices[k])) S.ctrl.devices[k] = next.devices[k];
    }
  }
  S.ctrl.synced = true;
  syncControlsUi();
  if (S.openMenu) renderDeviceMenu(S.openMenu);
}

function handleUiAction(action) {
  const act = typeof action === "string" ? action : (action && action.action);
  if (act === "swap") setVideoSwap(!S.swapped);
  else if (act === "fullscreen") toggleFullscreen();
}

if (typeof window !== "undefined") {
  window.__raloMacVideoState = applyControlState;
  window.__raloMacVideoUiAction = handleUiAction;
}

function resetControlsVisibility() {
  clearTimeout(S.hideControlsTimer);
  S.hideControlsTimer = null;
  S.controlsVisible = true;
  const stage = $("cv-stage");
  if (stage) {
    if (stage.dataset) stage.dataset.controls = "visible";
    if (stage.classList && typeof stage.classList.remove === "function") stage.classList.remove("cv-controls-hidden");
  }
}

function hideControls() {
  if (S.controlsHover || S.openMenu || S.ended || S.docked) return;
  S.controlsVisible = false;
  const stage = $("cv-stage");
  if (stage) {
    if (stage.dataset) stage.dataset.controls = "hidden";
    if (stage.classList && typeof stage.classList.add === "function") stage.classList.add("cv-controls-hidden");
  }
}

function showControls() {
  resetControlsVisibility();
  if (!S.controlsHover && !S.openMenu && !S.ended && !S.docked) {
    S.hideControlsTimer = setTimeout(hideControls, CONTROLS_HIDE_DELAY_MS);
  }
}

function toggleFit() {
  const box = $("cv-box");
  if (!box) return;
  box.classList.toggle("fill");
  syncZoomUi();
}

function exitZoom() {
  let changed = false;
  if (isFullscreen()) {
    const ex = document.exitFullscreen || document.webkitExitFullscreen;
    if (typeof ex === "function") {
      try {
        const r = ex.call(document);
        if (r && typeof r.catch === "function") r.catch(() => {});
      } catch (e) { /* ignore */ }
    }
    changed = true;
  }
  if (S.expanded) {
    S.expanded = false;
    changed = true;
  }
  syncZoomUi();
  return changed;
}

function toggleFullscreen() {
  if (isFullscreen() || S.expanded) {
    exitZoom();
    return;
  }
  const box = $("cv-box");
  if (!box) return;
  const req = box.requestFullscreen || box.webkitRequestFullscreen;
  const fsAllowed = typeof req === "function" && document.fullscreenEnabled !== false && document.webkitFullscreenEnabled !== false;
  if (fsAllowed) {
    try {
      const res = req.call(box);
      if (res && typeof res.then === "function") {
        res.then(
          () => { S.expanded = false; syncZoomUi(); },
          () => { S.expanded = true; syncZoomUi(); }
        );
      }
    } catch (e) {
      S.expanded = true;
    }
    syncZoomUi();
  } else {
    S.expanded = true;
    syncZoomUi();
  }
}

function dockWindow() {
  S.docked = true;
  S.vupError = null;
  S.vupRenderSig = "";
  clearTimeout(S.closeTimer);
  S.closeTimer = null;
  clearTimeout(S.volDebounceTimer);
  S.volDebounceTimer = null;
  closeDeviceMenu();
  resetControlsVisibility();
  if (S.timerTickId != null) { clearInterval(S.timerTickId); S.timerTickId = null; }
  if (S.pollTimerId != null) { clearInterval(S.pollTimerId); S.pollTimerId = null; }
  stopRemoteVideo();
  stopSelfVideo();
  if (!postIpc({ type: "dock_video_window" })) {
    try { window.close(); } catch (e) { /* ignore */ }
  }
}

function toVupSec(t) {
  const n = Number(t);
  return Number.isFinite(n) && n > 0 ? (n > 1e12 ? n / 1000 : n) : 0;
}

function updateTimerText() {
  const tm = $("cv-tm");
  const a = S.call;
  if (tm) {
    if (a && (a.status === "answered" || a.answered_at)) {
      const since = a.answered_at || a.started_at;
      tm.textContent = since ? fmtDur(Date.now() / 1000 - since) : "";
    } else {
      tm.textContent = "";
    }
  }
  const vu = a && a.diag && a.diag.video_upgrade;
  const vupBox = $("cv-vup");
  if (a && vu && vu.status === "pending" && vupBox && !vupBox.hidden) {
    const reqAt = toVupSec(vu.requested_at || vu.at);
    const exp = toVupSec(vu.expires_at) || (reqAt ? reqAt + (Number(vu.timeout_s) || 30) : 0);
    if (exp > 0) {
      const rem = Math.max(0, Math.ceil(exp - Date.now() / 1000));
      const cd = vupBox.querySelector ? vupBox.querySelector(".vup-cd") : null;
      if (cd) cd.textContent = " (" + rem + "s)";
      if (rem <= 0 && vu.direction === "in") {
        const autoKey = String(a.call_id) + "|" + String(reqAt || exp);
        if (S.vupAutoRejKey !== autoKey && !S.vupBusy) {
          S.vupAutoRejKey = autoKey;
          respondVideoUpgrade(false);
        }
      }
    }
  }
}

function clearVupBox() {
  S.vupRenderSig = "";
  const vup = $("cv-vup");
  if (!vup) return;
  vup.hidden = true;
  if (typeof vup.replaceChildren === "function") vup.replaceChildren();
  else vup.textContent = "";
}

function renderVideoUpgrade(a) {
  const box = $("cv-vup");
  if (!box) return;
  const cid = String((a && a.call_id) || "");
  if (S.vupError && S.vupError.id !== cid) S.vupError = null;
  const vu = a && a.diag && a.diag.video_upgrade;
  const reqAt = toVupSec(vu && (vu.requested_at || vu.at));
  if (S.vupError && S.vupError.reqAt && reqAt && S.vupError.reqAt !== reqAt) S.vupError = null;
  const errMsg = (S.vupError && S.vupError.id === cid) ? S.vupError.msg : "";
  if (!a || !vu || vu.status !== "pending") {
    if (errMsg && S.call && String(S.call.call_id) === cid) {
      const errSig = [cid, "err", errMsg].join("|");
      if (!box.hidden && S.vupRenderSig === errSig) return;
      S.vupRenderSig = errSig;
      const wrap = document.createElement("div");
      wrap.className = "vup-box";
      const errEl = document.createElement("div");
      errEl.className = "vup-err";
      errEl.setAttribute("role", "alert");
      errEl.textContent = window.RaloErrors.text(errMsg);
      wrap.appendChild(errEl);
      box.hidden = false;
      if (typeof box.replaceChildren === "function") box.replaceChildren(wrap);
      else { box.textContent = ""; box.appendChild(wrap); }
      return;
    }
    clearVupBox();
    return;
  }
  if (S.vupLocalStatus && S.vupLocalStatus.id === cid && S.vupLocalStatus.requested_at === reqAt && S.vupLocalStatus.status !== "pending") {
    clearVupBox();
    return;
  }
  const exp = toVupSec(vu.expires_at) || (reqAt ? reqAt + (Number(vu.timeout_s) || 30) : 0);
  const rem = exp > 0 ? Math.max(0, Math.ceil(exp - Date.now() / 1000)) : 30;
  const name = peerName(a);
  const sig = [cid, vu.direction || "", vu.status || "", reqAt, name, S.vupBusy ? 1 : 0, errMsg].join("|");
  if (!box.hidden && S.vupRenderSig === sig) {
    const cd = box.querySelector ? box.querySelector(".vup-cd") : null;
    if (cd) cd.textContent = " (" + rem + "s)";
    return;
  }
  S.vupRenderSig = sig;
  const wrap = document.createElement("div");
  wrap.className = "vup-box" + (vu.direction === "out" ? " vup-wait" : "");
  wrap.setAttribute("data-vup", vu.direction === "in" ? "incoming" : "outgoing");
  wrap.setAttribute("role", vu.direction === "in" ? "alertdialog" : "status");
  if (vu.direction === "in") {
    const msg = document.createElement("div");
    msg.className = "vup-msg";
    const txt = document.createElement("span");
    txt.className = "vup-txt";
    txt.textContent = name + " muốn bật video";
    const cd = document.createElement("span");
    cd.className = "vup-cd";
    cd.textContent = " (" + rem + "s)";
    msg.appendChild(txt);
    msg.appendChild(cd);
    const acts = document.createElement("div");
    acts.className = "vup-acts";
    const okBtn = document.createElement("button");
    okBtn.type = "button";
    okBtn.className = "vup-ok";
    okBtn.setAttribute("data-vup-act", "accept");
    okBtn.disabled = !!S.vupBusy;
    okBtn.textContent = "Đồng ý";
    okBtn.addEventListener("click", (e) => {
      if (e && typeof e.stopPropagation === "function") e.stopPropagation();
      respondVideoUpgrade(true);
    });
    const noBtn = document.createElement("button");
    noBtn.type = "button";
    noBtn.className = "vup-no";
    noBtn.setAttribute("data-vup-act", "reject");
    noBtn.disabled = !!S.vupBusy;
    noBtn.textContent = "Từ chối";
    noBtn.addEventListener("click", (e) => {
      if (e && typeof e.stopPropagation === "function") e.stopPropagation();
      respondVideoUpgrade(false);
    });
    acts.appendChild(okBtn);
    acts.appendChild(noBtn);
    wrap.appendChild(msg);
    wrap.appendChild(acts);
  } else {
    const txt = document.createElement("span");
    txt.className = "vup-txt";
    txt.textContent = "Đang chờ bên kia đồng ý bật video…";
    const cd = document.createElement("span");
    cd.className = "vup-cd";
    cd.textContent = " (" + rem + "s)";
    wrap.appendChild(txt);
    wrap.appendChild(cd);
  }
  if (errMsg) {
    const errEl = document.createElement("div");
    errEl.className = "vup-err";
    errEl.setAttribute("role", "alert");
    errEl.textContent = window.RaloErrors.text(errMsg);
    wrap.appendChild(errEl);
  }
  box.hidden = false;
  if (typeof box.replaceChildren === "function") box.replaceChildren(wrap);
  else {
    box.textContent = "";
    box.appendChild(wrap);
  }
}

async function respondVideoUpgrade(accept) {
  const a = S.call;
  if (!a || S.vupBusy) return null;
  const cid = String(a.call_id);
  const vu = a.diag && a.diag.video_upgrade;
  const reqAt = toVupSec(vu && (vu.requested_at || vu.at));
  S.vupBusy = true;
  S.vupError = null;
  renderVideoUpgrade(a);
  try {
    const r = await api("/api/call/upgrade_video", "POST", { call_id: a.call_id, action: accept ? "accept" : "reject" });
    if (r && !r.error && r.ok !== false) {
      if (S.call && String(S.call.call_id) === cid) {
        S.vupLocalStatus = { id: cid, requested_at: reqAt, status: accept ? "accepted" : "rejected" };
        if (S.call.diag && S.call.diag.video_upgrade) {
          S.call.diag.video_upgrade.status = accept ? "accepted" : "rejected";
        }
        await loadCalls();
      }
    } else if (S.call && String(S.call.call_id) === cid) {
      const detail = (r && (r.error || r.detail)) || "không rõ";
      S.vupError = { id: cid, reqAt, msg: (accept ? "Không đồng ý bật video được: " : "Không từ chối bật video được: ") + detail };
    }
    return r;
  } catch (e) {
    const msg = (e && e.message) || "network_error";
    if (S.call && String(S.call.call_id) === cid) {
      S.vupError = { id: cid, reqAt, msg: "Lỗi mạng khi phản hồi yêu cầu bật video" };
    }
    return { error: msg };
  } finally {
    if (!S.call || String(S.call.call_id) === cid) S.vupBusy = false;
    renderVideoUpgrade(S.call);
  }
}

function endAndClose() {
  clearTimeout(S.volDebounceTimer);
  S.volDebounceTimer = null;
  S.vupError = null;
  closeDeviceMenu();
  resetControlsVisibility();
  stopRemoteVideo();
  stopSelfVideo();
  clearVupBox();
  S.lastMediaVideo = false;
  const stage = $("cv-stage"), waitEl = $("cv-wait"), tm = $("cv-tm");
  if (stage) stage.dataset.state = "end";
  if (waitEl) {
    waitEl.textContent = "Cuộc gọi đã kết thúc";
    if (waitEl.classList) waitEl.classList.remove("warn");
  }
  if (tm) tm.textContent = "";
  if (!S.ended) {
    S.ended = true;
    if (!postIpc({ type: "close_video_window" })) {
      clearTimeout(S.closeTimer);
      S.closeTimer = setTimeout(() => {
        S.closeTimer = null;
        if (S.ended) {
          try { window.close(); } catch (e) { /* ignore */ }
        }
      }, 1500);
    }
  }
}

function render() {
  if (S.docked) return;
  const a = S.call;
  const wrongTarget = !!(S.targetCallId && a && String(a.call_id) !== S.targetCallId);
  const answered = !!a && (a.status === "answered" || !!a.answered_at);
  const upgradePending = a?.diag?.video_upgrade?.direction === "in" && a.diag.video_upgrade.status === "pending";
  const downgraded = !!a && answered && !isVideoCallActive(a) && !upgradePending;

  if (!a || wrongTarget || downgraded) {
    endAndClose();
    return;
  }

  clearTimeout(S.closeTimer);
  S.closeTimer = null;
  S.ended = false;

  const nm = $("cv-nm");
  const name = peerName(a);
  if (nm) nm.textContent = name;
  if (typeof document !== "undefined") document.title = name + " — Ralo";

  const stage = $("cv-stage"), waitEl = $("cv-wait");
  if (answered) {
    startRemoteVideo(a);
    if (S.remote && S.remote.id === String(a.call_id) && isVideoCallActive(a) && a.media && a.media.peer_video && typeof a.media.peer_video.on === "boolean" && typeof S.remote.setPeerVideo === "function") {
      S.remote.setPeerVideo(a.media.peer_video.on);
    }
    const ffmpegMissing = isVideoFfmpegMissing(a);
    if (stage && !$("cv-box")?.classList.contains("on")) stage.dataset.state = "wait";
    if (waitEl) {
      waitEl.textContent = ffmpegMissing ? FFMPEG_MISSING_MSG : "Đang chờ hình…";
      if (waitEl.classList) waitEl.classList.toggle("warn", ffmpegMissing);
    }
    startSelfVideo(a);
    const mediaVideo = !!(a.media && a.media.video && a.media.video.alive !== false);
    if (!S.lastMediaVideo && mediaVideo && !S.selfCamOn && S.self && typeof S.self.retryNow === "function") {
      S.self.retryNow();
    }
    S.lastMediaVideo = mediaVideo;
  } else {
    if (stage) stage.dataset.state = "wait";
    if (waitEl) {
      waitEl.textContent = "Đang chờ kết nối…";
      if (waitEl.classList) waitEl.classList.remove("warn");
    }
  }
  updateTimerText();
  renderVideoUpgrade(a);
  if (!S.ctrl.synced && a && a.media && a.media.gain && typeof a.media.gain.speaker === "number") {
    S.ctrl.volume = clampVolume(a.media.gain.speaker);
    syncControlsUi();
  }
}

async function loadCalls() {
  if (S.docked) return;
  try {
    const d = await api("/api/calls");
    if (S.docked || !d || d.error) return;
    S.call = d.active || null;
    render();
    if (S.call && !S.contactsLoaded && !S.friends.length && !S.groups.length) {
      await loadContacts();
    }
  } catch (e) { /* ignore */ }
}

function bindHoverControls(el) {
  if (!el) return;
  el.addEventListener("mouseenter", () => {
    S.controlsHover = true;
    showControls();
  });
  el.addEventListener("mouseleave", () => {
    S.controlsHover = false;
    showControls();
  });
}

function bindEvents() {
  const stage = $("cv-stage"), box = $("cv-box"), bar = $("cv-bar"), dockBar = $("cv-dock-bar");
  const btnFit = $("cv-fit"), btnSwap = $("cv-swap"), btnFs = $("cv-fs"), btnDock = $("cv-dock");
  const btnMic = $("cv-mic"), btnCam = $("cv-cam"), btnSpk = $("cv-spk"), btnHang = $("cv-hang"), volEl = $("cv-vol");
  const selfBox = $("cv-self"), remoteImg = $("cv-remote"), waitEl = $("cv-wait"), vupEl = $("cv-vup");

  if (vupEl) {
    vupEl.addEventListener("click", (e) => {
      if (e && typeof e.stopPropagation === "function") e.stopPropagation();
      showControls();
    });
  }

  if (bar) {
    bar.addEventListener("click", (e) => {
      if (typeof e.stopPropagation === "function") e.stopPropagation();
      if (S.openMenu) closeDeviceMenu();
      showControls();
    });
    bindHoverControls(bar);
  }
  if (dockBar) {
    dockBar.addEventListener("click", (e) => {
      if (typeof e.stopPropagation === "function") e.stopPropagation();
      if (S.openMenu && !hasAncestorClass(e.target, "zcall-grp")) {
        closeDeviceMenu();
      }
      showControls();
    });
    bindHoverControls(dockBar);
  }
  if (btnFit) btnFit.addEventListener("click", (e) => { if (typeof e.stopPropagation === "function") e.stopPropagation(); if (S.openMenu) closeDeviceMenu(); toggleFit(); showControls(); });
  if (btnSwap) btnSwap.addEventListener("click", (e) => { if (typeof e.stopPropagation === "function") e.stopPropagation(); if (S.openMenu) closeDeviceMenu(); setVideoSwap(!S.swapped); showControls(); });
  if (btnFs) btnFs.addEventListener("click", (e) => { if (typeof e.stopPropagation === "function") e.stopPropagation(); if (S.openMenu) closeDeviceMenu(); toggleFullscreen(); showControls(); });
  if (btnDock) btnDock.addEventListener("click", (e) => { if (typeof e.stopPropagation === "function") e.stopPropagation(); dockWindow(); });
  if (btnMic) btnMic.addEventListener("click", (e) => { if (typeof e.stopPropagation === "function") e.stopPropagation(); if (S.openMenu) closeDeviceMenu(); sendControl({ action: "toggle_mic" }); showControls(); });
  if (btnCam) btnCam.addEventListener("click", (e) => { if (typeof e.stopPropagation === "function") e.stopPropagation(); if (S.openMenu) closeDeviceMenu(); sendControl({ action: "toggle_cam" }); showControls(); });
  if (btnSpk) btnSpk.addEventListener("click", (e) => { if (typeof e.stopPropagation === "function") e.stopPropagation(); if (S.openMenu) closeDeviceMenu(); sendControl({ action: "toggle_speaker" }); showControls(); });
  if (btnHang) btnHang.addEventListener("click", (e) => { if (typeof e.stopPropagation === "function") e.stopPropagation(); if (S.openMenu) closeDeviceMenu(); sendControl({ action: "hangup" }); });

  if (volEl) {
    const onVolInput = () => {
      const level = clampVolume(volEl.value);
      S.ctrl.volume = level;
      syncControlsUi();
      clearTimeout(S.volDebounceTimer);
      S.volDebounceTimer = setTimeout(() => {
        S.volDebounceTimer = null;
        sendControl({ action: "set_volume", level });
      }, 120);
      showControls();
    };
    const onVolChange = () => {
      const level = clampVolume(volEl.value);
      S.ctrl.volume = level;
      syncControlsUi();
      clearTimeout(S.volDebounceTimer);
      S.volDebounceTimer = null;
      sendControl({ action: "set_volume", level });
      showControls();
    };
    volEl.addEventListener("input", onVolInput);
    volEl.addEventListener("change", onVolChange);
  }

  for (const kind of DEVICE_KINDS) {
    const pick = $("cv-" + kind + "-pick");
    if (pick) {
      pick.addEventListener("click", (e) => {
        if (typeof e.stopPropagation === "function") e.stopPropagation();
        toggleDeviceMenu(kind);
      });
    }
  }

  if (box) box.addEventListener("click", () => {
    if (S.openMenu) closeDeviceMenu();
    if (S._suppressClick) { S._suppressClick = false; return; }
    toggleFit();
    showControls();
  });

  bindPipInteraction(selfBox, () => !S.swapped);
  bindPipInteraction(remoteImg, () => S.swapped);
  bindPipInteraction(waitEl, () => S.swapped);

  if (stage) {
    for (const evType of ["mousemove", "pointermove", "pointerdown", "keydown"]) {
      stage.addEventListener(evType, () => { showControls(); });
    }
  }

  if (typeof document.addEventListener === "function") {
    document.addEventListener("fullscreenchange", syncZoomUi);
    document.addEventListener("webkitfullscreenchange", syncZoomUi);
    for (const evType of ["mousemove", "pointermove", "pointerdown"]) {
      document.addEventListener(evType, () => { showControls(); });
    }
    document.addEventListener("click", (e) => {
      if (S.openMenu && !hasAncestorClass(e && e.target, "zcall-grp")) {
        closeDeviceMenu();
        showControls();
      }
    });
    document.addEventListener("keydown", (e) => {
      showControls();
      if (e.key === "Escape") {
        if (S.openMenu) {
          if (typeof e.preventDefault === "function") e.preventDefault();
          closeDeviceMenu();
          showControls();
        } else if (isFullscreen() || S.expanded) {
          if (typeof e.preventDefault === "function") e.preventDefault();
          exitZoom();
        }
      }
    });
  }
}

bindEvents();
setPipCorner("br");
setVideoSwap(false);
renderSelfAvatar();
syncZoomUi();
syncControlsUi();
showControls();
sendControl({ action: "request_state" });

S.timerTickId = setInterval(updateTimerText, 1000);
S.pollTimerId = setInterval(noOverlap(loadCalls), 1500);
loadStatus();
loadContacts();
loadCalls();

if (typeof window !== "undefined" && typeof window.__CALL_VIDEO_TEST_HOOK__ === "function") {
  window.__CALL_VIDEO_TEST_HOOK__({
    S,
    CONTROLS_HIDE_DELAY_MS,
    withAcct,
    postIpc,
    hasSetSinkId,
    canShowSpeakerPicker,
    sendControl,
    applyControlState,
    handleUiAction,
    syncControlsUi,
    syncZoomUi,
    renderDeviceMenu,
    toggleDeviceMenu,
    closeDeviceMenu,
    showControls,
    hideControls,
    endAndClose,
    loadStatus,
    loadContacts,
    loadCalls,
    render,
    startRemoteVideo,
    stopRemoteVideo,
    startSelfVideo,
    stopSelfVideo,
    setSelfCamOn,
    setVideoSwap,
    setPipCorner,
    toggleFit,
    toggleFullscreen,
    exitZoom,
    dockWindow,
    isVideoCallActive,
    isVideoFfmpegMissing,
    FFMPEG_MISSING_MSG,
    peerName,
    renderVideoUpgrade,
    respondVideoUpgrade,
  });
}
})();
