// App UI logic: login view -> main view (contacts + calls rail) ->
// calls view (full history) -> call detail view -> services view.
// The page never sees session secrets; it only gets states + rows.
// Contacts are threads (addon model): a row's id IS the threadId
// (userId for a friend, groupId for a group); calls go by threadID.
const $ = (id) => document.getElementById(id);
function errText(v) {
  return (typeof window !== "undefined" && window.RaloErrors && typeof window.RaloErrors.text === "function")
    ? window.RaloErrors.text(v)
    : String(v ?? "");
}
let contacts = { friends: { rows: [] }, groups: { rows: [] } };
let callsData = { calls: [], active: null };
let currentFilter = "all";
let currentCall = null;
let detailCall = null; // the call shown in the detail view (may be
// an active call reloaded from /api/calls, not started here)
let ending = false; // an End request is in flight — ignore taps.
let calling = false; // a call request is in flight — ignore taps:
let callReqInFlight = false;
let recStarting = false;
// without this, a double tap on "Gọi" fires two concurrent
// /api/call/request calls (different callIds — epoch seconds plus
// the server's monotonic guard), so the peer's phone gets TWO
// invitations and the first call's log entry is superseded by the
// second. One tap = one invitation.
let currentThread = null; // the thread open in the chat view
// ({id, name, type, members}); row click opens chat, the "Goi"
// button still starts a call (startCall, unchanged).
let mediaRecorder = null;
let recChunks = [];
let recTimer = null;
let recDiscard = false;
// Trần tài nguyên (docs/QUY-TAC-TAI-NGUYEN.md): ghi âm tự dừng sau 10 phút (khối ghi nằm trong RAM); đổi/rời khung chat thì huỷ bản ghi + nhả micro.
const MAX_VOICE_REC_MS = 10 * 60 * 1000;
function cancelRecording() {
  if (mediaRecorder && mediaRecorder.state === "recording") {
    recDiscard = true;
    try { mediaRecorder.stop(); } catch (e) { recDiscard = false; }
  }
}
// Tick sau BỎ QUA nếu tick trước (yêu cầu mạng) chưa xong: mạng chậm không chất hàng chục yêu cầu treo.
function noOverlap(fn) {
  let since = 0, gen = 0;      // fetch ở trang này không có hạn chót: tick treo quá 30 s thì cho tick mới chạy (khỏi đứng mãi)
  return function () {
    if (since && Date.now() - since < 30000) return undefined;
    const my = ++gen;
    since = Date.now();
    const done = () => { if (gen === my) since = 0; };
    let r;
    try { r = fn(); } catch (e) { done(); throw e; }
    return Promise.resolve(r).finally(done);
  };
}
let lastTypingAt = 0;
let pollTimer = null;
let qrClient = null;
let qrGen = 0;
let callsTimer = null;
let clockTimer = null;
let svcCatalog = null; // /api/svc/catalog, loaded on first open
let svcThread = null; // {id, type, name} — thread the service panel acts on

// Contacts cache/429 state (mirror of server CONTACTS_TTL_SECONDS):
// the server caches contacts for 120s and backs off 60s after a 429.
// The reload button stays disabled until contactsBackoffUntil, and
// the meta line under "Danh bạ" shows cache/429 state + countdown.
const CONTACTS_TTL_SECONDS = 120;
let contactsBackoffUntil = 0;
let lastContactsMeta = null;
// Stale-while-revalidate follow-up (sửa lỗi load chậm 2026-11-05):
// khi /api/contacts trả cache cũ (stale=true), UI hiện danh bạ
// cũ ngay rồi hẹn loadMain() lại sau 3 giây để lấy dữ liệu mới
// mà lần làm mới nền vừa ghi vào cache. Timer bị hủy mỗi lần
// loadMain() chạy lại / đăng xuất, để không load chồng nhau.
let staleRefreshTimer = null;
function clearStaleRefresh() {
  if (staleRefreshTimer) {
    clearTimeout(staleRefreshTimer);
    staleRefreshTimer = null;
  }
}
function scheduleStaleRefresh() {
  clearStaleRefresh();
  staleRefreshTimer = setTimeout(() => {
    staleRefreshTimer = null;
    loadMain(false, true);
  }, 3000);
}

// -- desktop modal fallback (WKWebView blocks window.confirm / prompt) ---
let desktopPlatform = "";
function _uiModalDialog(msg, isPrompt, defVal) {
  return new Promise((resolve) => {
    const ov = document.createElement("div");
    ov.className = "modal-overlay";
    ov.style.display = "flex";
    ov.setAttribute("role", "dialog");
    ov.setAttribute("aria-modal", "true");
    const box = document.createElement("div");
    box.className = "modal-box";
    const textEl = document.createElement("div");
    textEl.className = "modal-sub";
    textEl.style.whiteSpace = "pre-wrap";
    textEl.textContent = String(msg == null ? "" : msg);
    box.appendChild(textEl);
    let inp = null;
    if (isPrompt) {
      inp = document.createElement("input");
      inp.type = "text";
      inp.className = "modal-select";
      inp.value = defVal == null ? "" : String(defVal);
      box.appendChild(inp);
    }
    const row = document.createElement("div");
    row.className = "modal-row";
    const cancel = document.createElement("button");
    cancel.type = "button";
    cancel.className = "btn btn-secondary";
    cancel.textContent = "Hủy";
    const ok = document.createElement("button");
    ok.type = "button";
    ok.className = "btn btn-primary";
    ok.textContent = "OK";
    row.appendChild(cancel);
    row.appendChild(ok);
    box.appendChild(row);
    ov.appendChild(box);
    document.body.appendChild(ov);

    let settled = false;
    const finish = (val) => {
      if (settled) return;
      settled = true;
      document.removeEventListener("keydown", onKey);
      if (ov.remove) ov.remove();
      else if (ov.parentNode) ov.parentNode.removeChild(ov);
      resolve(val);
    };
    const onKey = (e) => {
      if (!e) return;
      if (e.key === "Escape") {
        if (e.preventDefault) e.preventDefault();
        finish(isPrompt ? null : false);
      } else if (e.key === "Enter" && e.target !== cancel) {
        if (e.preventDefault) e.preventDefault();
        finish(isPrompt ? inp.value : true);
      }
    };
    document.addEventListener("keydown", onKey);
    cancel.onclick = () => finish(isPrompt ? null : false);
    ok.onclick = () => finish(isPrompt ? inp.value : true);
    if (inp) inp.focus();
    else ok.focus();
  });
}
function uiConfirm(msg) {
  if (desktopPlatform !== "macos") return Promise.resolve(window.confirm(msg));
  return _uiModalDialog(msg, false, "");
}
function uiPrompt(msg, defVal = "") {
  if (desktopPlatform !== "macos") return Promise.resolve(window.prompt(msg, defVal));
  return _uiModalDialog(msg, true, defVal);
}

// -- views ---------------------------------------------------------------
// View quyết định theo phiên, KHÔNG theo mặc định lúc tải trang:
// lúc tải chỉ có view-loading (trung tính) hiện; view-login chỉ
// hiện khi /api/status chứng minh là chưa đăng nhập, view-main
// chỉ hiện khi đã đăng nhập (xem loadMain). Trước sửa này,
// view-login hiện sẵn trong HTML rồi loadMain mới đổi view sau
// khi await /api/status — nên mỗi lần làm mới trang đều nháy
// trang QR dù phiên vẫn còn (lỗi 2026-11-05).
const VIEWS = ["view-loading", "view-login", "view-main", "view-calls", "view-call",
               "view-chat", "view-webhooks", "view-services", "view-devices", "view-account", "view-polls"];
let currentView = "";
function show(view) {
  currentView = view;
  if (view !== "view-chat") cancelRecording();
  if (view !== "view-login" && typeof stopQrPoll === "function") stopQrPoll();
  if (view === "view-login") {
    clearStaleRefresh();
    if (typeof stopInboxTimer === "function") stopInboxTimer();
    if (typeof stopChatPoll === "function") stopChatPoll();
  }
  VIEWS.forEach((v) => { $(v).style.display = (v === view ? "" : "none"); });
  // No contacts to search before login — hide the search box there.
  $("search").style.display =
    (view === "view-login" || view === "view-loading" ? "none" : "");
  $("nav-contacts").className =
    "nav-item" + ((view === "view-main" || view === "view-call" || view === "view-chat") ? " on" : "");
  $("nav-calls").className =
    "nav-item" + (view === "view-calls" ? " on" : "");
  $("nav-webhooks").className =
    "nav-item" + (view === "view-webhooks" ? " on" : "");
  $("nav-services").className =
    "nav-item" + (view === "view-services" ? " on" : "");
  $("nav-devices").className =
    "nav-item" + (view === "view-devices" ? " on" : "");
  $("nav-polls").className =
    "nav-item" + (view === "view-polls" ? " on" : "");
  $("nav-account").className =
    "nav-item" + (view === "view-account" ? " on" : "");
  closeMenu();
}

async function api(path, method, body) {
  const r = await fetch(path, {
    method: method || "GET",
    headers: { "Content-Type": "application/json" },
    body: body ? JSON.stringify(body) : undefined,
  });
  // Het phien dang nhap app (hoac chua dang nhap): ve trang dang nhap.
  // Trang /login la cong ngoai; QR Ralo nam sau no.
  if (r.status === 401) {
    window.location.href = (window.__zIng || "") + "/login";
    throw new Error("chua_dang_nhap_app");
  }
  return r.json();
}

// POST multipart (file/photo/voice): FormData, no JSON header.
// Timeout bat buoc: fetch mac dinh KHONG co timeout — neu may chu
// treo (khong tra loi), UI ket o "Dang gui..." mai ma khong bao
// loi (loi cam 07/11). Mac dinh 90 giay > timeout Ralo 60 giay
// cua server + du phong; voice duoc goi voi timeout dai hon vi
// server doi sang AAC truoc khi gui.
let API_FORM_TIMEOUT_MS = 90000;
async function apiForm(path, form, timeoutMs = API_FORM_TIMEOUT_MS) {
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), timeoutMs);
  try {
    const r = await fetch(path, { method: "POST", body: form, signal: ctrl.signal });
    if (r.status === 401) {
      window.location.href = (window.__zIng || "") + "/login";
      throw new Error("chua_dang_nhap_app");
    }
    if (typeof r.text === "function") {
      const txt = await r.text();
      if (!txt) {
        if (!r.ok) throw new Error("HTTP " + r.status);
        return {};
      }
      try {
        return JSON.parse(txt);
      } catch (err) {
        if (!r.ok) throw new Error("HTTP " + r.status);
        throw new Error("Máy chủ trả về dữ liệu không hợp lệ");
      }
    }
    try {
      return await r.json();
    } catch (err) {
      if (!r.ok) throw new Error("HTTP " + r.status);
      throw new Error("Máy chủ trả về dữ liệu không hợp lệ");
    }
  } catch (e) {
    if (e && e.name === "AbortError") {
      throw new Error("hết thời gian chờ " + Math.round(timeoutMs / 1000)
        + " giây — máy chủ không trả lời, file chưa chắc đã gửi");
    }
    throw e;
  } finally {
    clearTimeout(timer);
  }
}

// Giai ma anh de lay width/height co gioi han thoi gian: neu
// trinh duyet kẹt khong goi onload/onerror, promise cu treo mai
// (loi cam 07/11) — qua 5 giay thi gui voi 0x0 thay vi ket o
// "Dang gui..." khong bao loi.
let IMAGE_DIMS_TIMEOUT_MS = 5000;

// -- helpers ---------------------------------------------------------------
const TINTS = ["t0", "t1", "t2", "t3", "t4", "t5"];
function initials(name, id) {
  const words = (name || "").trim().split(/\s+/).filter(Boolean);
  if (words.length >= 2) return (words[0][0] + words[1][0]).toUpperCase();
  if (words.length === 1) return words[0].slice(0, 2).toUpperCase();
  return String(id || "?").slice(0, 2).toUpperCase();
}
function tintFor(id) {
  let h = 0;
  const s = String(id || "");
  for (let i = 0; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) >>> 0;
  return TINTS[h % TINTS.length];
}
function fmtTime(epochSec) {
  return new Date(epochSec * 1000).toLocaleString("vi-VN", {
    day: "2-digit", month: "2-digit", hour: "2-digit", minute: "2-digit",
  });
}
function fmtElapsed(epochSec) {
  const s = Math.max(0, Math.floor(Date.now() / 1000 - epochSec));
  const m = Math.floor(s / 60);
  return String(m).padStart(2, "0") + ":" + String(s % 60).padStart(2, "0");
}
function statusPill(status, requestSent) {
  // "sent" means step 1 (11300) went out, NOT that the peer is
  // ringing: the peer only rings once step 2 (11301) is sent,
  // and request_sent records exactly that. Showing "Đang đổ
  // chuông" for a call whose step 2 never left lied to the
  // user (live 07/11: step 2 stuck, chip still said ringing).
  // requestSent === true -> ringing; === false -> step 2 failed
  // (the call is still live until ended, but the attempt failed);
  // null/undefined -> step 2 not attempted yet.
  // "answered" (2026-11-08 fix) means the peer picked up: the
  // call is connected, NOT ringing any more. The media note
  // ("chưa có tiếng") lives on the active card, not the pill —
  // the pill only names the state.
  if (status === "answered") {
    return ["pill pill-accent", "Đang gọi"];
  }
  if (status === "sent") {
    if (requestSent === true) return ["pill pill-accent", "Đang đổ chuông"];
    if (requestSent === false) return ["pill pill-negative", "Lỗi"];
    return ["pill pill-neutral", "Đang gọi"];
  }
  if (status === "error") return ["pill pill-negative", "Lỗi"];
  return ["pill pill-neutral", "Đã kết thúc"];
}
function endReasonText(detail) {
  // The server records WHY a call ended in the entry's detail
  // ("user_end", "superseded_by_new_call", or
  // "user_end; zalo_endcall: <error>"). Show it in plain
  // Vietnamese instead of the raw key, so the history answers
  // "who ended this call" instead of only "it ended".
  if (!detail) return "";
  if (detail === "user_end")
    return "Đã kết thúc (người dùng bấm Kết thúc).";
  if (detail === "superseded_by_new_call")
    return "Đã kết thúc (bị thay bằng cuộc gọi mới).";
  if (detail === "ring_timeout")
    return "Đã hết thời gian đổ chuông (30 giây) — bên kia không "
      + "trả lời, cuộc gọi đã thành nhỡ.";
  const m = detail.match(/^user_end; zalo_(cancel|endcall): (.*)$/);
  if (m)
    return "Đã kết thúc (người dùng bấm Kết thúc; tín hiệu "
      + (m[1] === "cancel" ? "hủy" : "kết thúc")
      + " chưa được máy chủ Zalo xác nhận: " + m[2] + ").";
  const m2 = detail.match(/^ring_timeout; zalo_(cancel|endcall): (.*)$/);
  if (m2)
    return "Đã hết thời gian đổ chuông (30 giây) — bên kia không "
      + "trả lời; tín hiệu "
      + (m2[1] === "cancel" ? "hủy" : "kết thúc")
      + " chưa được máy chủ Zalo xác nhận: " + m2[2] + ".";
  return detail;
}
function typePill(type) {
  return type === "group" ? "Nhóm" : "Cá nhân";
}

// -- contacts list -----------------------------------------------------------
function allRows() {
  const f = (contacts.friends.rows || []).map((r) => ({ ...r, type: "user" }));
  const g = (contacts.groups.rows || []).map((r) => ({ ...r, type: "group" }));
  return { f, g, all: f.concat(g) };
}
const NAME_PLACEHOLDERS = new Set(["", "Tôi", "Người lạ", "Người dùng Ralo", "Nhóm Ralo", "Thành viên nhóm"]);
function isRealName(v, id) {
  const s = String(v == null ? "" : v).trim();
  return !!s && s !== String(id || "") && !NAME_PLACEHOLDERS.has(s);
}
function placeholderName(type, stranger) {
  return type === "group" ? "Nhóm Ralo" : stranger ? "Người lạ" : "Người dùng Ralo";
}
function displayName(c) {
  if (!c) return placeholderName("user", false);
  const tid = String(c.thread_id || c.id || c.sender_id || "");
  const type = c.type || c.thread_type || "user";
  if (isRealName(c.peer, tid)) return String(c.peer).trim();
  const rows = type === "group" ? (contacts.groups.rows || []) : allRows().all;
  const hit = tid ? rows.find((r) => String(r.id) === tid) : null;
  if (hit && isRealName(hit.name, tid)) return String(hit.name).trim();
  if (typeof currentThread !== "undefined" && currentThread && currentThread.type === "group" && Array.isArray(currentThread.top_members)) {
    const gm = currentThread.top_members.find((m) => m && String(m.id) === tid);
    if (gm && isRealName(gm.name, tid)) return String(gm.name).trim();
  }
  if (isRealName(c.name, tid)) return String(c.name).trim();
  if (isRealName(c.sender_name, tid)) return String(c.sender_name).trim();
  if (c.inGroup) return "Thành viên nhóm";
  const stranger = Boolean(c.stranger || c.contact_status === "stranger");
  return placeholderName(type, stranger);
}
function callPeerName(c) {
  return c ? displayName(c) : "";
}
function renderList() {
  const { f, g, all } = allRows();
  $("count-all").textContent = all.length;
  $("count-friends").textContent = f.length;
  $("count-groups").textContent = g.length;
  const rows = currentFilter === "friends" ? f
    : currentFilter === "groups" ? g : all;
  const q = $("search").value.trim().toLowerCase();
  const shown = rows.filter((r) =>
    !q || (r.name || "").toLowerCase().includes(q)
    || String(r.id || "").toLowerCase().includes(q));
  const ul = $("list");
  ul.innerHTML = "";
  shown.forEach((r) => {
    const li = document.createElement("li");
    li.dataset.threadId = r.id;
    li.dataset.threadType = r.type;
    const av = document.createElement("span");
    av.className = "avatar " + tintFor(r.id);
    av.textContent = initials(r.name, r.id);
    const main = document.createElement("div");
    main.className = "row-main";
    const name = document.createElement("div");
    name.className = "row-name";
    name.textContent = displayName(r);
    const sub = document.createElement("div");
    sub.className = "row-sub";
    const tid = document.createElement("span");
    tid.className = "mono";
    tid.textContent = r.id;
    sub.appendChild(document.createTextNode(typePill(r.type) + " · "));
    sub.appendChild(tid);
    if (r.type === "group") {
      // Số thành viên HIỂN THỊ lấy từ r.member_count (totalMember /
      // memberIds / currentMems phía server) — KHÔNG đếm
      // r.members.length: members chỉ là topMember (danh sách hiển
      // thị, có thể rỗng dù nhóm đông) và chỉ dùng cho partners khi
      // gọi nhóm. Trước sửa này mọi nhóm đều hiện "0 thành viên".
      const n = (typeof r.member_count === "number")
        ? r.member_count : (r.members ? r.members.length : 0);
      sub.appendChild(document.createTextNode(" · " + n + " thành viên"));
    }
    main.appendChild(name);
    main.appendChild(sub);
    // Tin den tu kenh sync: xem truoc tin moi nhat + huy hieu so
    // tin chua doc (xem refreshInboxSummary). Khong co tin den thi
    // hang trong nhu cu.
    const info = inboxSummary[r.id + "|" + r.type];
    if (info && info.last && info.last.text) {
      const last = document.createElement("div");
      last.className = "row-last";
      const who = displayName({ id: info.last.sender_id, name: info.last.sender_name, type: "user" });
      last.textContent = (who ? who + ": " : "")
        + info.last.text
        + (info.last.time ? " · " + fmtTime(info.last.time) : "");
      main.appendChild(last);
    }
    let badgeEl = null;
    if (info && info.unread > 0) {
      badgeEl = document.createElement("span");
      badgeEl.className = "unread-badge";
      badgeEl.textContent = info.unread > 99 ? "99+" : String(info.unread);
      badgeEl.title = info.unread + " tin chưa đọc";
    }
    const pill = document.createElement("span");
    pill.className = "pill " + (r.type === "group" ? "pill-accent" : "pill-neutral");
    pill.textContent = typePill(r.type);
    const call = document.createElement("button");
    call.type = "button";
    call.className = "btn btn-secondary row-call";
    call.textContent = "Gọi";
    call.onclick = (e) => { e.stopPropagation(); startCall(r); };
    let vcall = null;
    if (r.type !== "group") {
      vcall = document.createElement("button");
      vcall.type = "button";
      vcall.className = "btn btn-secondary row-call";
      vcall.textContent = "Video";
      vcall.title = "Gọi video";
      vcall.onclick = (e) => { e.stopPropagation(); startCall(r, "video"); };
    }
    const svc = document.createElement("button");
    svc.type = "button";
    svc.className = "btn btn-text row-svc";
    svc.textContent = "Dịch vụ";
    svc.title = "Mở panel Dịch vụ cho thread này";
    svc.onclick = (e) => { e.stopPropagation(); openServices(r); };
    li.appendChild(av);
    li.appendChild(main);
    if (badgeEl) li.appendChild(badgeEl);
    li.appendChild(pill);
    li.appendChild(svc);
    if (vcall) li.appendChild(vcall);
    li.appendChild(call);
    // Row tap opens the thread's chat (Ralo PC style); the "Goi"
    // button beside it still starts a call by threadID.
    li.onclick = () => openThread(r);
    ul.appendChild(li);
  });
  const empty = $("list-empty");
  if (shown.length === 0) {
    empty.hidden = false;
    empty.textContent = q
      ? "Không tìm thấy tên hoặc threadID này."
      : currentFilter === "friends" ? "Chưa có bạn bè nào."
      : currentFilter === "groups" ? "Chưa có nhóm nào."
      : "Chưa có bạn bè hay nhóm nào.";
  } else {
    empty.hidden = true;
  }
}

// -- tin den (kenh sync) ------------------------------------------------
// Map "threadId|type" -> {unread, last} tu /api/inbox/summary; renderList
// dung de gan huy hieu + xem truoc tin moi nhat o thread list. Chi
// goi API nay (khong goi Ralo): tin den do server day vao Inbox qua
// kenh sync long-poll 99100 (xem sync_poll.py). Timer 15 giay, chi
// ve lai list khi summary that su doi (tranh nhap nhay khi cuon/tim).
let inboxSummary = {};
let inboxSummaryJson = "";
let inboxTimer = null;
async function refreshInboxSummary() {
  try {
    const data = await api("/api/inbox/summary");
    const map = {};
    (data.threads || []).forEach((t) => {
      map[t.thread_id + "|" + t.type] = t;
    });
    const json = JSON.stringify(map);
    if (json === inboxSummaryJson) return;
    inboxSummary = map;
    inboxSummaryJson = json;
    renderList();
  } catch (e) { /* lan sau thu lai; list cu van dung duoc */ }
}
function startInboxTimer() {
  if (!inboxTimer) {
    inboxTimer = setInterval(noOverlap(refreshInboxSummary), 6000);
    refreshInboxSummary();
  }
}
function stopInboxTimer() {
  if (inboxTimer) { clearInterval(inboxTimer); inboxTimer = null; }
}

// -- trang thai kenh sync o chan khung chat ---------------------------
// Truoc day dong chu o chan khung chat la text tinh trong app.html
// ("kenh nhan tin (sync) chua co") — hien mai du poller co dang
// chay that hay khong, vi khong co dong JS nao doc st.sync tu
// /api/status. Tu nay updateSyncNote() ve lai dong chu theo dung
// trang thai that tra ve tu server (xem AppState.sync_status):
// chi "no_endpoints" that (server khong cap endpoint) moi bao
// quet QR lai; "refresh_failed" thi bao thu ket noi lai truoc.
function syncNoteText(sync) {
  if (sync === "running") {
    return { text: "Tin nhắn đến tự cập nhật qua kênh sync (đang chạy) — tin mới sẽ tự hiện trong khung chat.",
             showRetry: false };
  }
  if (sync === "no_endpoints") {
    return { text: "Tin nhắn đến chưa tự cập nhật — máy chủ chưa cấp kênh nhận tin (sync) cho phiên này. Bấm “Thử kết nối lại” để lấy lại kênh; nếu vẫn không được, đăng xuất rồi quét QR lại một lần.",
             showRetry: true };
  }
  if (sync === "refresh_failed") {
    return { text: "Tin nhắn đến chưa tự cập nhật — không lấy được kênh sync từ Zalo (lỗi làm mới phiên). Bấm “Thử kết nối lại”; nếu vẫn không được, đăng xuất rồi quét QR lại một lần.",
             showRetry: true };
  }
  if (sync === "kicked_out") {
    return { text: "Kênh nhận tin (sync) của phiên PC/Web đã bị Zalo đá hoặc thu hồi từ xa (remote_revoked) — cần đăng nhập lại (quét QR) để nhận tin đến.",
             showRetry: false };
  }
  if (sync === "auth_failed") {
    return { text: "Phiên PC/Web đã hết hạn hoặc bị từ chối (session_rejected) — cần đăng nhập lại (quét QR).",
             showRetry: false };
  }
  if (sync === "backoff") {
    return { text: "Kênh nhận tin (sync) đang tự động nối lại sau lỗi tạm thời…",
             showRetry: true };
  }
  if (sync === "stopped") {
    return { text: "Kênh nhận tin (sync) đang dừng — bấm “Thử kết nối lại” để mở lại.",
             showRetry: true };
  }
  if (sync === "logged_out") {
    return { text: "Chưa đăng nhập nên chưa có kênh nhận tin.",
             showRetry: false };
  }
  return { text: "Chưa rõ trạng thái kênh nhận tin — bấm “Tải lại lịch sử” để xem lịch sử nhóm mới nhất.",
           showRetry: false };
}
function updateSyncNote(sync) {
  const note = syncNoteText(sync);
  const el = $("chat-sync-note");
  if (el) el.textContent = note.text;
  const btn = $("btn-sync-retry");
  if (btn) btn.hidden = !note.showRetry;
}
let syncRetrying = false;
async function retrySync() {
  if (syncRetrying) return;
  syncRetrying = true;
  const btn = $("btn-sync-retry");
  if (btn) btn.disabled = true;
  try {
    const r = await api("/api/sync/retry", "POST", {});
    updateSyncNote(r.sync);
    if (!r.ok && r.retry_after_seconds) {
      const n = $("chat-notice");
      n.hidden = false;
      n.textContent = "Vừa thử kết nối lại — thử lại sau "
        + r.retry_after_seconds + " giây.";
    }
  } catch (e) {
    const n = $("chat-notice");
    n.hidden = false;
    n.textContent = "Không kết nối lại được: lỗi mạng.";
  }
  if (btn) btn.disabled = false;
  syncRetrying = false;
}

function fmtClock(epochSec) {
  return new Date(epochSec * 1000).toLocaleTimeString("vi-VN", {
    hour: "2-digit", minute: "2-digit", second: "2-digit",
  });
}
// How many seconds of server backoff are left (0 when none).
function backoffLeft() {
  return Math.max(0, Math.ceil((contactsBackoffUntil - Date.now()) / 1000));
}
function setContactsBackoff(seconds) {
  if (seconds > 0) {
    contactsBackoffUntil = Date.now() + seconds * 1000;
  }
  updateReloadButton();
}
// The reload button respects the server backoff: while it lasts the
// button is disabled and counts down — tapping it again would only
// hammer Ralo harder (that is how the 7x burst happened). The retry
// button in the error box follows the same rule.
function updateReloadButton() {
  const left = backoffLeft();
  const reload = $("btn-reload-contacts");
  if (reload) {
    reload.disabled = left > 0;
    reload.textContent = left > 0 ? ("Tải lại (" + left + " giây)") : "Tải lại";
  }
  const retry = $("btn-retry-contacts");
  if (retry) {
    retry.disabled = left > 0;
    retry.textContent = left > 0 ? ("Tải lại (" + left + " giây)") : "Tải lại";
  }
}
// Meta line under "Danh bạ": fresh / cached / 429 state, in plain
// Vietnamese. The 429 countdown ticks via the 1s clock timer.
function updateContactsMeta(data) {
  if (data) lastContactsMeta = data;
  const el = $("contacts-meta");
  if (!el) return;
  const d = lastContactsMeta;
  if (!d || d.fetched_at === undefined) { el.textContent = ""; el.className = "contacts-meta"; return; }
  const when = fmtClock(d.fetched_at);
  const left = backoffLeft();
  // rate_limited alone is stale history once the wait has passed —
  // only a live countdown (left > 0) keeps the warning up.
  if (left > 0) {
    el.textContent = "Zalo đang giới hạn (429) — đang hiển thị danh bạ đã lưu lúc "
      + when + ", thử lại sau " + Math.max(left, d.retry_after_seconds || 0) + " giây.";
    el.className = "contacts-meta warn";
    return;
  }
  if (d.source === "cache-after-429") {
    el.textContent = "Danh bạ đã lưu lúc " + when + " (Zalo vừa giới hạn, đã qua cơn).";
    el.className = "contacts-meta";
    return;
  }
  if (d.stale) {
    // Cache cũ đã hết TTL, vừa trả ngay trong lúc chờ làm mới nền:
    // hiện rõ là đang tải bản mới (loadMain sẽ tự tải lại sau
    // 3 giây để lấy dữ liệu mới).
    el.textContent = "Danh bạ đã lưu lúc " + when + " — đang tải bản mới…";
    el.className = "contacts-meta";
    return;
  }
  if (d.source === "cache") {
    const freshIn = Math.max(0, CONTACTS_TTL_SECONDS - (d.age_seconds || 0));
    el.textContent = "Danh bạ đã lưu lúc " + when + " — sẽ tải mới sau "
      + freshIn + " giây (bấm “Tải lại” để lấy mới ngay).";
    el.className = "contacts-meta";
    return;
  }
  el.textContent = "Vừa cập nhật lúc " + when + ".";
  el.className = "contacts-meta";
}

async function loadMain(force, background) {
  clearStaleRefresh();
  // Quyết định view theo phiên TRƯỚC khi vẽ view chính: chỉ khi
  // /api/status trả về mới biết đã đăng nhập hay chưa. Trong lúc
  // chờ, view-loading (trung tính) vẫn hiện — tuyệt đối không vẽ
  // trang QR khi chưa chứng minh được là chưa đăng nhập (lỗi nháy
  // QR 2026-11-05). Nếu không kết nối được máy chủ thì ở lại màn
  // hình chờ với câu báo lỗi, cũng không hiện trang QR.
  let st;
  try {
    st = await api("/api/status");
  } catch (e) {
    const onMainOrLoading = $("view-main").style.display !== "none" || $("view-loading").style.display !== "none";
    if (!background || onMainOrLoading) {
      $("loading-text").textContent =
        "Không kết nối được máy chủ. Thử tải lại trang.";
      show("view-loading");
      stopCallsTimers();
      stopInboxTimer();
    }
    return;
  }
  try {
    const ar = await fetch("/api/app/status");
    if (ar && ar.ok) {
      const s = await ar.json();
      desktopPlatform = s && s.desktop ? s.desktop : "";
    }
  } catch (e) { /* giu desktopPlatform hien tai */ }
  $("who").textContent = st.login
    ? ((st.client === "mobile" || st.session_mode === "mobile")
        ? ("Đã đăng nhập kiểu Điện thoại: " + (st.phonenum || st.uid || "tài khoản Zalo"))
        : (st.client === "pc" || st.client === "web")
          ? ("Đã đăng nhập kiểu " + (st.client === "pc" ? "PC" : "Web") + ": " + (st.phonenum || "tài khoản Zalo"))
          : ("Đã đăng nhập: " + (st.phonenum || "tài khoản Zalo")))
    : "Chưa đăng nhập";
  // Chan khung chat phan anh dung trang thai sync that tu /api/status
  // (st.sync) — khong de text tinh "chua co" cu hien mai.
  updateSyncNote(st.sync);
  // Version marker: shows which image/commit the server is really
  // running, so a redeploy can be verified at a glance.
  if (st.version) $("app-version").textContent = "Phiên bản: " + st.version;
  $("engine-note").textContent = st.engine && st.engine.detail
    ? ("Tiếng: " + st.engine.detail) : "";
  if (!st.login) {
    const pcSess = st.sessions && st.sessions.pc_web;
    const clientKind = String((pcSess && pcSess.client) || st.client || "").toLowerCase();
    const label = clientKind === "web" ? "Phiên Web" : clientKind === "pc" ? "Phiên PC" : "Phiên PC/Web";
    const end = st.health && st.health.last_session_end;
    const detail = end && end.detail;
    const tEnd = st.health && st.health.last_transport_end;
    const tDetail = String((tEnd && tEnd.detail) || "");
    const lastLogin = st.health && st.health.last_login;
    const transportStale = Boolean(lastLogin && tEnd && Number(lastLogin.t) > Number(tEnd.t));
    const ws = st.ws || {};
    const is3003 = detail !== "local_logout"
      && detail !== "session_rejected"
      && !transportStale
      && (Number(ws.last_close && ws.last_close.code) === 3003 || /3003|KICKOUT/i.test(tDetail));
    const phone = st.sessions && st.sessions.phone;
    const phoneActive = Boolean(phone && phone.logged_in && !phone.expired_code);
    const serverNotice = pcSess && String(pcSess.session_end_notice || "").trim();
    const qrSt = $("qr-status");
    if (qrSt) {
      if (st.session_mode === "mobile") {
        qrSt.textContent = st.session_notice || "";
      } else if (serverNotice) {
        qrSt.textContent = serverNotice;
      } else if (is3003) {
        qrSt.textContent = phoneActive
          ? `${label} bị Zalo đăng xuất vì tài khoản vừa đăng nhập kiểu Điện thoại (cùng lúc chỉ giữ được một).`
          : `${label} bị Zalo đăng xuất (3003 KICKOUT_BY_WORKER) — có thể tài khoản vừa đăng nhập kiểu Điện thoại hoặc ở nơi khác (cùng lúc chỉ giữ được một).`;
      } else if (detail === "remote_revoked" || st.sync === "kicked_out" || ws.kicked) {
        qrSt.textContent = `${label} đã bị đá hoặc đăng nhập ở nơi khác (remote_revoked). App không tự đăng nhập lại; hãy bấm “Lấy mã QR” khi sẵn sàng.`;
      } else if (detail === "session_rejected" || st.sync === "auth_failed") {
        qrSt.textContent = `${label} đã hết hạn hoặc bị từ chối (session_rejected). Hãy bấm “Lấy mã QR” để đăng nhập lại.`;
      } else if (detail === "local_logout") {
        qrSt.textContent = `Bạn đã đăng xuất ${label.toLowerCase()} trước đó.`;
      }
    }
    show("view-login");
    stopCallsTimers();
    stopInboxTimer();
    return;
  }
  // force=true only from an intentional "Tải lại" tap: the server
  // skips the TTL then, but still honours the 429 backoff. Every
  // other loadMain() call (tab switch, back from a call, end call)
  // is a plain load and is served from the server cache in TTL.
  const err = $("contacts-error");
  try {
    const data = await api("/api/contacts" + (force ? "?force=1" : ""));
    if (data.error) {
      // 429 with no cache to serve: a dry error, but with the wait
      // stated and the reload button locked until it passes.
      if (data.retry_after_seconds) setContactsBackoff(data.retry_after_seconds);
      err.hidden = false;
      $("contacts-error-text").textContent = "Lỗi tải danh bạ: " + errText(data.error);
      updateContactsMeta(null);
    } else {
      // A 429 WITH cache still returns rows (source cache-after-429):
      // show the list, not an error — plus the wait, in the meta line.
      if (data.rate_limited && data.retry_after_seconds) {
        setContactsBackoff(data.retry_after_seconds);
      }
      err.hidden = true;
      contacts = data;
      updateContactsMeta(data);
      // Stale-while-revalidate: danh bạ cũ vừa hiện ngay; hẹn tải
      // lại sau 3 giây để lấy bản mới mà lần làm mới nền vừa ghi
      // vào cache (xem scheduleStaleRefresh). Không hẹn khi dữ liệu
      // đã tươi / còn trong TTL — chỉ khi stale mới cần lần tải nữa.
      if (data.stale) scheduleStaleRefresh();
    }
  } catch (e) {
    if (e && e.message === "chua_dang_nhap_app") return;
    err.hidden = false;
    $("contacts-error-text").textContent = "Lỗi tải danh bạ: " + (e && e.message ? e.message : e);
    updateContactsMeta(null);
  }
  updateReloadButton();
  renderList();
  renderSvcThreadOptions();
  await loadCalls();
  startCallsTimers();
  startInboxTimer();
  const onMainOrLoading = $("view-main").style.display !== "none" || $("view-loading").style.display !== "none";
  if (!background || onMainOrLoading) show("view-main");
}

// -- services: the 96 addon services, grouped, acting on the
// selected thread. Supported ops get a real form + Run button;
// anything else shows its status + reason and NO fake button.
const SVC_STATUS_LABEL = {
  supported: "Thao tác được",
  chat: "Thuộc khung chat",
  zalobot: "Thuộc máy chủ zalobot",
  view: "Đã xem được",
  unsupported: "Chưa hỗ trợ",
};
const SVC_STATUS_PILL = {
  supported: "pill pill-positive",
  chat: "pill pill-neutral",
  zalobot: "pill pill-neutral",
  view: "pill pill-accent",
  unsupported: "pill pill-negative",
};

function svcCurrentThread() {
  const typed = $("svc-thread-id").value.trim();
  if (typed) {
    return { id: typed, type: $("svc-thread-type").value,
             name: svcThread && svcThread.id === typed
               ? svcThread.name : "" };
  }
  if (svcThread) return svcThread;
  const sel = $("svc-thread");
  if (sel && sel.value) {
    const opt = sel.options[sel.selectedIndex];
    return { id: sel.value, type: opt.dataset.type || "user",
             name: opt.textContent.split(" · ")[0] };
  }
  return null;
}

function renderSvcThreadOptions() {
  const sel = $("svc-thread");
  if (!sel) return;
  const keep = svcThread ? svcThread.id : sel.value;
  sel.innerHTML = "";
  const { f, g, all } = allRows();
  all.forEach((r) => {
    const o = document.createElement("option");
    o.value = r.id;
    o.dataset.type = r.type;
    o.textContent = displayName(r) + " · " + r.id;
    sel.appendChild(o);
  });
  if (keep) sel.value = keep;
  if (sel.value && !svcThread) {
    const opt = sel.options[sel.selectedIndex];
    svcThread = { id: sel.value, type: opt.dataset.type || "user",
                  name: (opt.textContent || "").split(" · ")[0] };
  }
  syncSvcThreadBox();
}

function syncSvcThreadBox() {
  const t = svcCurrentThread();
  const name = $("svc-thread-name");
  if (!t) { name.textContent = "Chưa chọn thread nào."; return; }
  $("svc-thread-type").value = t.type;
  name.textContent = (t.name ? t.name + " · " : "")
    + t.id + " · " + typePill(t.type);
}

function openServices(row) {
  svcThread = { id: row.id, type: row.type, name: displayName(row) };
  $("svc-thread-id").value = "";
  renderSvcThreadOptions();
  if ($("svc-thread")) $("svc-thread").value = row.id;
  syncSvcThreadBox();
  loadServices().then(() => show("view-services"));
}

async function loadServices() {
  if (!svcCatalog) {
    try {
      svcCatalog = await api("/api/svc/catalog");
    } catch (e) {
      $("svc-counts").textContent =
        "Không tải được danh mục dịch vụ: " + e;
      return;
    }
  }
  renderServices();
}

function renderServices() {
  const cat = svcCatalog;
  if (!cat || !cat.services) return;
  const box = $("svc-groups");
  box.innerHTML = "";
  let total = 0;
  const addSection = (title, entries, id) => {
    if (!entries.length) return;
    const sec = document.createElement("section");
    sec.className = "svc-group";
    sec.dataset.group = id;
    const h = document.createElement("h2");
    h.className = "svc-group-title";
    h.textContent = title + " (" + entries.length + ")";
    sec.appendChild(h);
    const ul = document.createElement("ul");
    ul.className = "svc-list";
    entries.forEach((s) => { ul.appendChild(svcRow(svcWithExtras(s), cat)); total += 1; });
    sec.appendChild(ul);
    box.appendChild(sec);
  };
  (cat.groups || []).forEach((g) => addSection(g.label, cat.services.filter((s) => s.group === g.id), g.id));
  // API mo rong (zca-js): moi API mot dong, gom theo nhom (domain), khong sot cai nao.
  const known = new Set(cat.services.map((s) => s.action).filter(Boolean).concat(cat.services.map((s) => s.addon)));
  const extras = ((cat.zca && cat.zca.apis) || []).filter((a) => !a.covered_by && !known.has(a.action))
    .map(svcFromZca);
  const byDomain = {};
  extras.forEach((e) => { (byDomain[e.zdomain] = byDomain[e.zdomain] || []).push(e); });
  Object.keys(byDomain).sort().forEach((d) => addSection("Mở rộng · " + d, byDomain[d], "zca-" + d));
  $("svc-counts").textContent = total + " dịch vụ, mỗi dịch vụ có form hoặc nút ngay trên trang này ("
    + cat.services.length + " dịch vụ gốc + " + extras.length + " API mở rộng). Gõ vào ô tìm để lọc.";
  if (svcGroupFilter && !box.querySelector('.svc-group[data-group="' + svcGroupFilter + '"]')) svcGroupFilter = "";
  renderSvcTabs();
  svcFilter();
  syncSvcThreadBox();
}

function svcWithExtras(s) {
  if (s.addon !== "send_sticker") return s;     // gui sticker theo tu khoa (tu tim roi gui)
  const fields = (s.fields || []).map((f) => (f.key === "sticker_id" ? Object.assign({}, f, { required: false }) : f));
  fields.push({ key: "keyword", label: "Từ khoá sticker (thay cho Sticker ID)", required: false },
              { key: "pick", label: "Chọn: first hoặc random", required: false });
  return Object.assign({}, s, { fields });
}

// Thanh nhom: «Tat ca» + moi nhom mot nut; bam nut nao thi chi hien nhom do (ket hop voi o tim). Truoc day moi nhom chi la mot tieu de
// trong MOT trang dai nen bam khong thay doi gi (loi chu may 12/11: «phan chia ra nhung kich vao chi ra mot trang»).
let svcGroupFilter = "";
function renderSvcTabs() {
  const bar = $("svc-tabs");
  if (!bar) return;
  bar.innerHTML = "";
  const sections = Array.from(document.querySelectorAll("#svc-groups .svc-group"));
  const make = (id, label, count) => {
    const b = document.createElement("button");
    b.type = "button";
    b.className = "svc-tab" + (svcGroupFilter === id ? " on" : "");
    b.setAttribute("role", "tab");
    b.setAttribute("aria-selected", String(svcGroupFilter === id));
    b.dataset.group = id;
    b.textContent = label + (count != null ? " (" + count + ")" : "");
    b.onclick = () => { svcGroupFilter = id; renderSvcTabs(); svcFilter(); };
    bar.appendChild(b);
  };
  make("", "Tất cả", sections.reduce((n, s) => n + s.querySelectorAll(".svc-row").length, 0));
  sections.forEach((sec) => {
    const title = sec.querySelector(".svc-group-title");
    const label = (title ? title.textContent : sec.dataset.group || "").replace(/\s*\(\d+\)\s*$/, "");
    make(sec.dataset.group || "", label, sec.querySelectorAll(".svc-row").length);
  });
}

function svcFilter() {
  const q = (($("svc-search") && $("svc-search").value) || "").trim().toLowerCase();
  document.querySelectorAll("#svc-groups .svc-row").forEach((li) => {
    li.style.display = !q || (li.dataset.q || "").includes(q) ? "" : "none";
  });
  document.querySelectorAll("#svc-groups .svc-group").forEach((sec) => {
    const any = Array.from(sec.querySelectorAll(".svc-row")).some((li) => li.style.display !== "none");
    const wanted = !svcGroupFilter || sec.dataset.group === svcGroupFilter;
    sec.style.display = (any && wanted) ? "" : "none";
  });
}

// Mot API zca-js -> muc dich vu co form (cac truong lay tu args; raw/manual co them o `params` JSON).
function svcFromZca(a) {
  const fields = (a.args || []).map((x) => ({ key: x.name, label: x.name + " (" + x.type + ")", required: !!x.required }));
  const needParams = a.mode === "raw" || a.mode === "manual";
  if (needParams) {
    fields.push({ key: "params", label: "params (JSON nguyên khối)"
      + (a.mode === "raw" ? "" : " — bắt buộc cho API này"), required: a.mode === "manual" });
  }
  return { zca: true, zdomain: a.domain || "khac", label: a.action, addon: a.name, desc: a.summary || "", status: "supported",
           action: a.action, thread: "none", danger: !!a.danger, fields: fields, reason: a.reason || "", mode: a.mode };
}

function svcRow(s, cat) {
  const li = document.createElement("li");
  li.className = "svc-row" + (s.danger ? " svc-danger" : "");
  li.dataset.svc = s.addon || s.action || s.label;
  li.dataset.q = ((s.label || "") + " " + (s.addon || "") + " " + (s.action || "") + " " + (s.desc || "")).toLowerCase();
  li.dataset.ui = "info";
  const main = document.createElement("div");
  main.className = "svc-main";
  const name = document.createElement("div");
  name.className = "svc-name";
  name.textContent = s.label;
  const sub = document.createElement("div");
  sub.className = "row-sub";
  sub.textContent = s.addon + (s.pc ? " · " + s.pc : "");
  main.appendChild(name);
  main.appendChild(sub);
  if (s.desc) {
    const d = document.createElement("div");
    d.className = "svc-desc";
    d.textContent = s.desc;
    main.appendChild(d);
  }
  if (s.status === "supported" && s.body_unverified) {
    const w = document.createElement("div");
    w.className = "svc-warn";
    w.textContent = "Body chưa xác minh thật — path và mã có trong "
      + "bundle, body dùng tham số addon.";
    main.appendChild(w);
  }
  if (s.status !== "supported" && s.reason) {
    const r = document.createElement("div");
    r.className = "svc-reason";
    r.textContent = s.reason;
    main.appendChild(r);
  }
  const pill = document.createElement("span");
  pill.className = SVC_STATUS_PILL[s.status] || "pill pill-neutral";
  pill.textContent = SVC_STATUS_LABEL[s.status] || s.status;
  li.appendChild(main);
  li.appendChild(pill);
  if (s.status === "chat" || s.status === "view" || s.status === "zalobot") {
    const ex = svcSpecialForm(s, cat);
    if (ex) { li.appendChild(ex.form); li.dataset.ui = ex.ui; }
  }
  if (s.status === "supported" && s.action) {
    li.dataset.ui = "form";
    const form = document.createElement("div");
    form.className = "svc-form";
    const inputs = {};
    (s.fields || []).forEach((f) => {
      const lab = document.createElement("label");
      lab.className = "svc-field";
      const cap = document.createElement("span");
      cap.textContent = f.label + (f.required ? " *" : "");
      const inp = document.createElement("input");
      inp.type = "text";
      inp.placeholder = f.label;
      inp.setAttribute("aria-label", f.label);
      lab.appendChild(cap);
      lab.appendChild(inp);
      form.appendChild(lab);
      inputs[f.key] = inp;
    });
    const run = document.createElement("button");
    run.type = "button";
    run.className = "btn " + (s.danger ? "btn-danger-outline svc-run"
      : "btn-secondary svc-run");
    run.textContent = "Chạy";
    run.onclick = () => runSvc(s, inputs, run);
    form.appendChild(run);
    li.appendChild(form);
  }
  return li;
}

// -- Form rieng cho dich vu GUI TIN (chat), XEM (view) va TAI KHOAN/WEBHOOK (zalobot): moi dich vu deu co form/nut tren WebUI ----------
const SVC_FILE_SERVICES = {
  send_file: { kind: "file", multi: false }, send_video: { kind: "file", multi: false }, send_image: { kind: "photo", multi: false },
  send_image_to_user: { kind: "photo", multi: false, type: "user" }, send_image_to_group: { kind: "photo", multi: false, type: "group" },
  send_images_to_user: { kind: "photo", multi: true, type: "user" }, send_images_to_group: { kind: "photo", multi: true, type: "group" },
  send_voice: { kind: "voice", multi: false },
};

function svcMk(tag, cls, text) {
  const el = document.createElement(tag);
  if (cls) el.className = cls;
  if (text !== undefined) el.textContent = text;
  return el;
}
function svcSelect(options, blankLabel) {
  const sel = svcMk("select");
  if (blankLabel !== undefined) { const o = svcMk("option", "", blankLabel); o.value = ""; sel.appendChild(o); }
  options.forEach((x) => {
    const o = svcMk("option", "", Array.isArray(x) ? x[1] : x);
    o.value = Array.isArray(x) ? x[0] : x;
    sel.appendChild(o);
  });
  return sel;
}

function svcSpecialForm(s, cat) {
  const name = s.addon;
  const ui = (cat && cat.ui) || { emoji: {}, reactions: [], style: { size: [], color: [], toggle: [], auto_color: [] } };
  const form = svcMk("div", "svc-form");
  const inputs = {};
  const add = (key, label, el) => {
    const lab = svcMk("label", "svc-field");
    lab.appendChild(svcMk("span", "", label));
    lab.appendChild(el);
    form.appendChild(lab);
    inputs[key] = el;
    return el;
  };
  const btn = (text, fn, danger, confirmText) => {
    const b = svcMk("button", "btn " + (danger ? "btn-danger-outline" : "btn-secondary") + " svc-run", text);
    b.type = "button";
    b.onclick = async () => {
      if (confirmText && !(await uiConfirm(confirmText))) return;
      b.disabled = true;
      try { await fn(); } catch (e) { svcResult("Lỗi: " + (e.message || e), false); } finally { b.disabled = false; }
    };
    form.appendChild(b);
    return b;
  };
  const showJson = (title, data) => svcResult(title + ": " + JSON.stringify(data), true);
  const thread = () => {
    const t = svcCurrentThread();
    if (!t) svcResult("Chọn một thread trước (ở ô Thread thao tác).", false);
    return t;
  };
  const val = (k) => (inputs[k] ? (inputs[k].value || "").trim() : "");

  if (s.status === "chat") {
    if (name === "send_card") {
      form.appendChild(svcMk("div", "svc-reason", "Chưa hỗ trợ: app Ralo PC chưa có đường gửi danh thiếp."));
      return { form, ui: "info" };
    }
    if (name === "send_message") {
      add("message", "Nội dung *", svcMk("textarea"));
      add("format", "Định dạng chữ", svcSelect(["plain", "markdown"]));
      const st = ui.style || {};
      add("size", "Cỡ chữ", svcSelect(st.size || [], "(mặc định)"));
      add("color", "Màu chữ", svcSelect(st.color || [], "(mặc định)"));
      ["bold", "italic", "underline", "heading"].forEach((k) =>
        add(k, { bold: "In đậm", italic: "In nghiêng", underline: "Gạch chân", heading: "Tiêu đề" }[k], svcSelect(st.toggle || [], "(mặc định)")));
      add("auto_color", "Màu cho chế độ auto", svcSelect(st.auto_color || [], "(đỏ)"));
      add("emoji", "Emoji (chèn đầu tin)", svcSelect(Object.keys(ui.emoji || {}).map((k) => [k, (ui.emoji[k] || "") + " " + k]), "(không)"));
      add("zalo_emoji", "Emoji Zalo (mã /-heart…)", svcSelect(ui.reactions || [], "(không)"));
      add("auto_emoji", "Tự thêm emoji", svcSelect([["true", "Bật"], ["false", "Tắt"]], "(mặc định)"));
      add("auto_emphasis", "Tự nhấn mạnh số (màu)", svcSelect(["red", "orange", "yellow", "green"], "(không)"));
      const styleKeys = ["size", "color", "bold", "italic", "underline", "heading", "auto_color"];
      const resetFields = styleKeys.concat(["emoji", "zalo_emoji", "auto_emoji", "auto_emphasis"]);
      let partialRetryPending = false;
      btn("Gửi", async () => {
        const t = thread(); if (!t) return;
        if (!val("message")) { svcResult("Thiếu: Nội dung.", false); return; }
        const body = { type: t.type, message: inputs.message.value, format: val("format") || "plain" };
        const style = {};
        styleKeys.forEach((k) => { if (val(k)) style[k] = val(k); });
        if (Object.keys(style).length) body.style = style;
        if (val("emoji")) body.emoji = val("emoji");
        if (val("zalo_emoji")) body.zalo_emoji = val("zalo_emoji");
        if (val("auto_emoji")) body.auto_emoji = val("auto_emoji") === "true";
        if (val("auto_emphasis")) body.auto_emphasis = val("auto_emphasis");
        const r = await api("/api/thread/" + encodeURIComponent(t.id) + "/send", "POST", body);
        if (r && r.error) {
          if (r.partial) {
            const sentMsgs = Array.isArray(r.sent) ? r.sent.filter(Boolean) : [];
            const sentParts = Number(r.sent_parts) || sentMsgs.length;
            const totalParts = Number(r.parts) || 0;
            const remaining = typeof r.remaining === "string" ? r.remaining : "";
            inputs.message.value = remaining;
            if (inputs.format) inputs.format.value = "plain";
            resetFields.forEach((k) => { if (inputs[k]) inputs[k].value = ""; });
            partialRetryPending = Boolean(remaining);
            const partLabel = totalParts > 0
              ? ("Đã gửi " + sentParts + "/" + totalParts + " đoạn, phần còn lại bị lỗi: ")
              : "Đã gửi một phần, phần còn lại bị lỗi: ";
            svcResult(
              partLabel + errText(r.error) + (remaining ? " (đã giữ phần chưa gửi trong ô Nội dung; bấm Gửi để gửi tiếp)" : ""),
              false
            );
            return;
          }
          svcResult("Lỗi: " + errText(r.error), false);
          return;
        }
        if (partialRetryPending) {
          inputs.message.value = "";
          partialRetryPending = false;
        }
        showJson("Đã gửi", (r && r.data) || r);
      });
      return { form, ui: "form" };
    }
    if (name === "send_link") {
      add("link", "Đường link *", svcMk("input"));
      add("message", "Lời nhắn kèm theo", svcMk("input"));
      btn("Gửi", async () => {
        const t = thread(); if (!t) return;
        if (!val("link")) { svcResult("Thiếu: Đường link.", false); return; }
        const r = await api("/api/thread/" + encodeURIComponent(t.id) + "/sendlink", "POST", { type: t.type, link: val("link"), message: val("message") });
        if (r.error) svcResult("Lỗi: " + errText(r.error), false); else showJson("Đã gửi", r.data || r);
      });
      return { form, ui: "form" };
    }
    const fs = SVC_FILE_SERVICES[name];
    if (fs) {
      const fi = svcMk("input");
      fi.type = "file";
      if (fs.multi) fi.multiple = true;
      if (fs.kind === "photo") fi.accept = "image/*";
      else if (fs.kind === "voice") fi.accept = "audio/*";
      add("file", (fs.multi ? "Các tệp *" : "Tệp *"), fi);
      btn("Gửi", async () => {
        const t = thread(); if (!t) return;
        const files = Array.from(fi.files || []);
        if (!files.length) { svcResult("Chưa chọn tệp.", false); return; }
        const type = fs.type || t.type;
        const out = [];
        for (const f of files) {
          const fd = new FormData();
          fd.append("type", type);
          if (fs.kind !== "voice") fd.append("kind", fs.kind);
          fd.append("file", f, f.name);
          const r = await apiForm("/api/thread/" + encodeURIComponent(t.id) + (fs.kind === "voice" ? "/sendvoice" : "/sendfile"), fd,
                                  fs.kind === "voice" ? 180000 : undefined);
          out.push(r.error ? r.error : "ok");
        }
        showJson("Kết quả từng tệp", out);
      });
      return { form, ui: "form" };
    }
    return null;
  }
  if (s.status === "view") {
    btn("Xem", async () => {
      const c = await api("/api/contacts");
      const list = name === "get_all_friends" ? (c.friends || {}) : (c.groups || {});
      const rows = list.rows || [];
      showJson(name + " (" + rows.length + ")", rows.slice(0, 50));
    });
    return { form, ui: "button" };
  }
  // zalobot: tai khoan / webhook / proxy
  if (name === "get_logged_accounts" || name === "get_account_details") {
    btn("Xem", async () => {
      const st = await api("/api/status");
      showJson(name, { logged_in: !!st.login, uid: st.uid, phone: st.phonenum, version: st.version });
    });
    return { form, ui: "button" };
  }
  if (name === "get_account_webhooks" || name === "get_account_webhook") {
    btn("Xem", async () => { const r = await api("/api/webhooks"); showJson(name, r.config || r); });
    return { form, ui: "button" };
  }
  if (name === "set_account_webhook") {
    btn("Mở mục Webhook để đặt", async () => { await loadWebhooks(); });
    return { form, ui: "button" };
  }
  if (name === "delete_account_webhook") {
    btn("Xoá mọi webhook", async () => {
      const cfg = {};
      WEBHOOK_KINDS.forEach((k) => { cfg[k + "_webhook_url"] = ""; cfg[k + "_enabled"] = false; });
      const r = await api("/api/webhooks", "POST", cfg);
      if (r.error) svcResult("Lỗi: " + errText(r.error), false); else showJson("Đã xoá", r.config || r);
    }, true, "Xoá toàn bộ cấu hình webhook?");
    return { form, ui: "button" };
  }
  if (name === "get_login_qr") {
    btn("Lấy mã QR (đăng nhập lại)", async () => {
      qrClient = null;
      qrGen++;
      stopQrPoll();
      show("view-login");
      $("qr-img").style.display = "none";
      $("qr-wait").style.display = "";
      $("btn-qr-again").style.display = "none";
      $("qr-status").textContent = "Hãy chọn kiểu đăng nhập (Web hoặc PC) trước khi lấy mã QR.";
    }, true,
        "Đăng nhập lại bằng mã QR sẽ thay phiên PC/Web hiện tại. Tiếp tục?");
    return { form, ui: "button" };
  }
  // get_proxies / add_proxy / remove_proxy: app Ralo PC chay mot tai khoan, khong co proxy
  form.appendChild(svcMk("div", "svc-reason", "Không áp dụng: app Ralo PC chạy một tài khoản và không có proxy theo tài khoản."));
  return { form, ui: "info" };
}

function svcResult(text, ok) {
  const box = $("svc-result");
  box.hidden = false;
  box.className = "svc-result" + (ok ? " svc-ok" : " svc-err");
  box.textContent = text;
}

async function runSvc(s, inputs, btn) {
  const t = svcCurrentThread();
  if (s.thread !== "none" && !t) {
    svcResult("Chọn một thread trước (ở ô Thread thao tác).", false);
    return;
  }
  if (s.danger && !(await uiConfirm(
      "Thao tác “" + s.label + "” không hoàn tác được. Chạy tiếp?"))) {
    return;
  }
  const body = {};
  if (t && !s.zca) { body.thread_id = t.id; body.type = t.type; }
  let missing = null;
  (s.fields || []).forEach((f) => {
    const v = inputs[f.key] ? inputs[f.key].value.trim() : "";
    if (v) body[f.key] = v;
    else if (f.required && !(s.zca && t && /^(thread_?id|group_?id)$/i.test(f.key))
             && !(s.addon === "send_sticker" && f.key === "sticker_id")) missing = f.label;
  });
  if (s.zca && t) {          // API zca: truong threadId/groupId/type de trong thi lay tu thread dang chon
    (s.fields || []).forEach((f) => {
      if (body[f.key]) return;
      if (/^(thread_?id|group_?id)$/i.test(f.key)) body[f.key] = t.id;
      else if (f.key === "type" && s.fields.some((x) => /^(thread_?id)$/i.test(x.key))) body[f.key] = t.type === "group" ? "1" : "0";
    });
  }
  if (s.addon === "send_sticker" && !body.sticker_id && body.keyword) {      // gui sticker theo tu khoa
    try {
      const f = await api("/api/svc/search_sticker", "POST", { keyword: body.keyword, limit: 20 });
      const list = (f.data || []).filter((x) => x && x.sticker_id);
      if (!list.length) { svcResult("Không tìm thấy sticker cho từ khoá “" + body.keyword + "”.", false); return; }
      const pick = body.pick === "random" ? list[Math.floor(Math.random() * list.length)] : list[0];
      body.sticker_id = String(pick.sticker_id); body.cate_id = String(pick.cate_id); body.sticker_type = String(pick.type);
    } catch (e) { svcResult("Lỗi tìm sticker: " + e, false); return; }
    delete body.keyword; delete body.pick;
  }
  if (s.addon === "send_sticker" && !body.sticker_id) { svcResult("Thiếu: Sticker ID hoặc Từ khoá sticker.", false); return; }
  if (!missing && body.params) {
    try { body.params = JSON.parse(body.params); } catch (e) { svcResult("params phải là JSON hợp lệ.", false); return; }
  }
  if (missing) {
    svcResult("Thiếu: " + missing + ".", false);
    return;
  }
  btn.disabled = true;
  svcResult("Đang chạy “" + s.label + "”…", true);
  try {
    const r = await api("/api/svc/" + s.action, "POST", body);
    if (r.ok) {
      svcResult("Xong “" + s.label + "”: "
        + JSON.stringify(r.data), true);
    } else {
      svcResult("Lỗi “" + s.label + "”: "
        + (r.error || JSON.stringify(r)), false);
    }
  } catch (e) {
    svcResult("Lỗi mạng khi chạy “" + s.label + "”: " + e, false);
  } finally {
    btn.disabled = false;
  }
}

// -- calls: active + history ----------------------------------------------
function renderCalls() {
  const q = $("search").value.trim().toLowerCase();
  const active = callsData.active;
  // Nav dot + top-bar pill follow the live call.
  $("nav-call-dot").hidden = !active;
  const pill = $("topbar-call");
  if (active) {
    pill.hidden = false;
    // Only "ringing" once step 2 (11301) is actually sent:
    // request_sent is the only honest signal; before that the
    // call is still being placed and the peer may not be
    // ringing at all (live 07/11: step 2 stuck, chip lied).
    // An answered call (2026-11-08 fix) is connected, not
    // ringing any more — it says "Đang gọi".
    pill.textContent = (active.status === "answered"
      ? "Đang gọi: "
      : active.request_sent === true
        ? "Đang đổ chuông: "
        : "Đang gọi: ") + callPeerName(active);
  } else {
    pill.hidden = true;
  }
  // Rail: active card + recent 5.
  const railActive = $("rail-active");
  railActive.innerHTML = "";
  if (active) railActive.appendChild(activeCard(active));
  const shown = callsData.calls.filter((c) =>
    !q || callPeerName(c).toLowerCase().includes(q)
    || String(c.thread_id || "").toLowerCase().includes(q));
  const feed = $("rail-history");
  feed.innerHTML = "";
  shown.slice(0, 5).forEach((c) => feed.appendChild(feedRow(c)));
  $("rail-empty").hidden = shown.length !== 0;
  $("rail-view-all").style.display = shown.length > 5 ? "" : "none";
  // Full view: whole history as a table.
  const tb = $("calls-history");
  tb.innerHTML = "";
  shown.forEach((c) => tb.appendChild(historyRow(c)));
  $("calls-empty").hidden = shown.length !== 0;
  // Active card on the full view too.
  const full = $("calls-active");
  full.innerHTML = "";
  if (active) full.appendChild(activeCard(active));
}

function activeCard(c) {
  const div = document.createElement("div");
  div.className = "call-card";
  const peer = document.createElement("div");
  peer.className = "call-peer";
  peer.textContent = callPeerName(c);
  const meta = document.createElement("div");
  meta.className = "call-meta";
  const tid = document.createElement("span");
  tid.className = "mono";
  tid.textContent = c.thread_id;
  meta.appendChild(document.createTextNode(typePill(c.type) + " · "));
  meta.appendChild(tid);
  const row = document.createElement("div");
  row.className = "call-status-row";
  const pill = document.createElement("span");
  const [cls, label] = statusPill(c.status, c.request_sent);
  pill.className = cls;
  pill.textContent = label;
  const timer = document.createElement("span");
  timer.className = "num";
  timer.dataset.timer = c.started_at;
  timer.textContent = fmtElapsed(c.started_at);
  row.appendChild(pill);
  row.appendChild(timer);
  // Answered but SRTP unwired (2026-11-08 fix): say so plainly
  // on the card — the call is connected but has no voice yet
  // (missing SRTP key), instead of implying voice works or
  // dropping the call. The server sends media.srtp only while
  // the transport runs.
  let mediaNote = null;
  if (c.status === "answered" && c.media
      && c.media.srtp === "not-wired") {
    mediaNote = document.createElement("div");
    mediaNote.className = "row-sub";
    mediaNote.textContent = "Đã nối — chưa có tiếng (thiếu khoá SRTP).";
  }
  const actions = document.createElement("div");
  actions.className = "call-actions";
  const end = document.createElement("button");
  end.type = "button";
  end.className = "btn btn-secondary";
  end.textContent = "Kết thúc";
  end.onclick = () => endCall();
  const open = document.createElement("button");
  open.type = "button";
  open.className = "btn btn-text";
  open.textContent = "Xem chi tiết";
  open.onclick = () => showCallDetail(c);
  actions.appendChild(end);
  actions.appendChild(open);
  div.appendChild(peer);
  div.appendChild(meta);
  div.appendChild(row);
  if (mediaNote) div.appendChild(mediaNote);
  div.appendChild(actions);
  return div;
}

function feedRow(c) {
  const li = document.createElement("li");
  const main = document.createElement("div");
  main.className = "feed-main";
  const name = document.createElement("div");
  name.className = "feed-name";
  name.textContent = callPeerName(c);
  // Rail tracking must show the thread ID (same as the active card
  // and the history table): the rail is the view the user watches
  // while a call is live, and feed rows previously showed only the
  // name + time/type, so a call could not be matched to its thread.
  const tid = document.createElement("div");
  tid.className = "feed-tid mono";
  tid.textContent = c.thread_id;
  const sub = document.createElement("div");
  sub.className = "feed-sub";
  sub.textContent = fmtTime(c.started_at) + " · " + typePill(c.type);
  main.appendChild(name);
  main.appendChild(tid);
  main.appendChild(sub);
  const pill = document.createElement("span");
  const [cls, label] = statusPill(c.status, c.request_sent);
  pill.className = cls;
  pill.textContent = label;
  if (c.detail) pill.title = c.status === "ended"
    ? endReasonText(c.detail) : c.detail;
  li.appendChild(main);
  li.appendChild(pill);
  return li;
}

function historyRow(c) {
  const tr = document.createElement("tr");
  const tdTime = document.createElement("td");
  tdTime.className = "num";
  tdTime.textContent = fmtTime(c.started_at);
  const tdPeer = document.createElement("td");
  tdPeer.textContent = callPeerName(c);
  const tdTid = document.createElement("td");
  const tid = document.createElement("span");
  tid.className = "mono";
  tid.textContent = c.thread_id;
  tdTid.appendChild(tid);
  const tdType = document.createElement("td");
  tdType.textContent = typePill(c.type);
  const tdRes = document.createElement("td");
  const pill = document.createElement("span");
  const [cls, label] = statusPill(c.status, c.request_sent);
  pill.className = cls;
  pill.textContent = label;
  tdRes.appendChild(pill);
  if (c.detail) {
    const d = document.createElement("div");
    d.className = "row-sub";
    d.textContent = c.status === "ended"
      ? endReasonText(c.detail) : c.detail;
    tdRes.appendChild(d);
  }
  tr.appendChild(tdTime);
  tr.appendChild(tdPeer);
  tr.appendChild(tdTid);
  tr.appendChild(tdType);
  tr.appendChild(tdRes);
  return tr;
}

function callAccountPath(path) {
  const account = new URLSearchParams(window.location.search || "").get("account");
  return account ? path + (path.includes("?") ? "&" : "?") + "account=" + encodeURIComponent(account) : path;
}

async function loadCalls() {
  let updated = false;
  try {
    const next = await api(callAccountPath("/api/calls"));
    if (next && Array.isArray(next.calls)) { callsData = next; updated = true; }
  } catch (e) { /* keep the last good data; the rail stays as-is */ }
  renderCalls();
  // The live call ended somewhere else (ring timeout on the server,
  // peer reject/end): the detail view must not keep showing
  // "ringing" with a ticking timer after the call is gone (live
  // 2026-11-07 09:03 — the screen kept reporting the call as
  // connecting after it had ended). Only when currentCall is set:
  // viewing a history entry's detail (detailCall without
  // currentCall) must stay put, and the view only switches when
  // the call view is actually visible.
  if (updated && !callReqInFlight && currentCall && !callsData.active) {
    const gone = !callsData.calls.some((c) =>
      String(c.call_id) === String(currentCall.callId)
      && (c.status === "sent" || c.status === "answered"));
    if (gone) {
      currentCall = null;
      detailCall = null;
      stopCallMedia();
      if ($("view-call").style.display !== "none") show("view-main");
    }
  }
  if ($("view-call").style.display !== "none" && (currentCall || detailCall)) {
    renderCallDetail();
  }
}

function startCallsTimers() {
  if (!callsTimer) callsTimer = setInterval(noOverlap(loadCalls), 3000);
  if (!clockTimer) {
    clockTimer = setInterval(() => {
      document.querySelectorAll("[data-timer]").forEach((el) => {
        el.textContent = fmtElapsed(parseFloat(el.dataset.timer));
      });
      const t = $("call-timer");
      if (currentCall) t.textContent = fmtElapsed(currentCall.started_at);
      // 1s tick for the contacts reload countdown + 429 meta line.
      if (contactsBackoffUntil) {
        updateReloadButton();
        if (lastContactsMeta) updateContactsMeta();
        if (backoffLeft() === 0) contactsBackoffUntil = 0;
      }
    }, 1000);
  }
}
function stopCallsTimers() {
  if (callsTimer) { clearInterval(callsTimer); callsTimer = null; }
  if (clockTimer) { clearInterval(clockTimer); clockTimer = null; }
}

// -- chat theo thread -------------------------------------------------
function chatThreadParam() {
  return "?type=" + (currentThread.type === "group" ? "group" : "user");
}

let threadSeq = 0;
const _localPhotoUrls = new Set();
function revokeLocalPhotoUrls() {
  if (typeof URL !== "undefined" && URL.revokeObjectURL) {
    for (const u of _localPhotoUrls) {
      try { URL.revokeObjectURL(u); } catch (e) {}
    }
  }
  _localPhotoUrls.clear();
}
function openThread(row) {
  cancelRecording();
  threadSeq++;
  currentThread = row;
  _rendered = [];
  _threadFiles = {};
  $("chat-history").innerHTML = "";
  revokeLocalPhotoUrls();
  const av = $("chat-avatar");
  av.className = "avatar " + tintFor(row.id);
  av.textContent = initials(row.name, row.id);
  $("chat-name").textContent = displayName(row);
  $("chat-type").textContent = typePill(row.type || "user");
  $("chat-thread").textContent = row.id;
  // Member count: only show when known (>0). The group rows' member
  // list can be empty while the real count is not (topMember is
  // partial) — showing "0 thanh vien" would be wrong.
  const memberCount = row.type === "group"
    ? ((typeof row.member_count === "number") ? row.member_count : (row.members ? row.members.length : 0))
    : 0;
  $("chat-members").textContent =
    memberCount > 0 ? (" · " + memberCount + " thành viên") : "";
  $("chat-input").value = "";
  setReplyTo(null);                              // doi cuoc tro chuyen: bo tra loi dang cho
  chatLastTime = 0;
  show("view-chat");
  loadThreadHistory();
  startChatPoll();
}

// -- tin den tu hien trong thread dang mo ---------------------------------
// UI hoi /api/thread/<id>/updates moi 5 giay (chi doc Inbox o RAM,
// khong goi Ralo — tranh 429 khi tai lai lich su lien tuc). Tin moi
// duoc noi vao list da ve, dedup theo id. Roi khoi view-chat thi
// tick tu dung (khong can hook them vao nav).
let chatPollTimer = null;
let chatLastTime = 0;
function stopChatPoll() {
  if (chatPollTimer) { clearInterval(chatPollTimer); chatPollTimer = null; }
}
const CHAT_POLL_MS = 2500;       // truoc day 5000: tin den hien cham
let chatPollBusy = false;
async function pollChatOnce() {
  if (!currentThread || $("view-chat").style.display === "none") {
    stopChatPoll();
    return;
  }
  if (chatPollBusy) return;
  const target = currentThread;
  const curSeq = () => (typeof threadSeq === "number" ? threadSeq : 0);
  const seq = curSeq();
  const param = "?type=" + (target.type === "group" ? "group" : "user");
  chatPollBusy = true;
  try {
    // after = moc moi nhat - 1 giay: tin den cung giay voi tin
    // moi nhat da ve van khong lot (dedup theo id o duoi lo
    // trung lap).
    const data = await api("/api/thread/" + encodeURIComponent(target.id)
      + "/updates" + param + "&after=" + Math.max(0, chatLastTime - 1));
    if (seq !== curSeq()) return;
    if (data.error || !data.messages || !data.messages.length) return;
    let cur = chatRenderedMessages();
    let seen = new Set(cur.map((m) => String(m.id || m.client_id || "")));
    let fresh = data.messages.filter(
      (m) => !seen.has(String(m.id || m.client_id || "")));
    if (fresh.length) {
      // File moi den co the da tai xong o server: lay lai
      // trang thai file truoc khi ve de nut Tai xuong hien dung.
      await refreshThreadFiles(seq, target);
      if (seq !== curSeq()) return;
      cur = chatRenderedMessages();
      seen = new Set(cur.map((m) => String(m.id || m.client_id || "")));
      fresh = data.messages.filter(
        (m) => !seen.has(String(m.id || m.client_id || "")));
      if (fresh.length) renderMessages([...cur, ...fresh]);
    }
  } catch (e) { /* tick sau thu lai; khong bao gio pha khung chat */ }
  finally { chatPollBusy = false; }
}
function startChatPoll() {
  stopChatPoll();
  chatPollTimer = setInterval(pollChatOnce, CHAT_POLL_MS);
}

// -- mo lai man hinh / tab quay lai / co mang lai: LAM TUOI NGAY ------
// Tat man hinh hoac tab bi an thi trinh duyet ham timer (tick 5-15 giay
// thanh phut), nen tin moi khong hien cho toi lan tick sau. Khi quay lai
// (visibilitychange, pageshow, focus, online) hoi ngay: hop thu, cuoc goi,
// va tin cua thread dang mo (the Tele: «tin moi co ngay khi mo man hinh»).
function resumeRefresh() {
  try {
    if (typeof currentView === "string" && (currentView === "view-login" || currentView === "view-loading")) return;
    if (typeof refreshInboxSummary === "function") refreshInboxSummary();
    if (typeof loadCalls === "function" && callsTimer) loadCalls();
    if (currentThread && $("view-chat").style.display !== "none") pollChatOnce();
  } catch (e) { /* lan sau thu lai */ }
}
document.addEventListener("visibilitychange", () => { if (!document.hidden) resumeRefresh(); });
window.addEventListener("pageshow", resumeRefresh);
window.addEventListener("focus", resumeRefresh);
window.addEventListener("online", resumeRefresh);

// -- file den: tai ve + gui lai (file_inbox.py) ----------------------
// _threadFiles: msg_id -> ban ghi registry (tu /api/file/list) cua
// thread dang mo; de bong bong file hien nut Tai xuong / Chuyen
// tiep + anh den hien dang hinh thay vi bong bong trong.
let _threadFiles = {};
function fmtFileSize(n) {
  if (n === null || n === undefined || n === "" || isNaN(Number(n))) return "";
  const v = Number(n);
  if (v < 1024) return v + " B";
  if (v < 1048576) return (v / 1024).toFixed(1) + " KB";
  return (v / 1048576).toFixed(1) + " MB";
}
function fileDownloadUrl(m) {
  if (!currentThread || !m || !m.id) return "";
  return "/api/file/download?thread_type="
    + encodeURIComponent(currentThread.type === "group" ? "group" : "user")
    + "&thread_id=" + encodeURIComponent(currentThread.id)
    + "&msg_id=" + encodeURIComponent(m.id);
}
function fileRecord(m) {
  return (m && m.id && _threadFiles[String(m.id)]) || null;
}
async function refreshThreadFiles(expectedSeq, expectedTarget) {
  const target = expectedTarget || currentThread;
  const seq = expectedSeq !== undefined ? expectedSeq : threadSeq;
  if (!target) return;
  try {
    const data = await api("/api/file/list?thread_type="
      + (target.type === "group" ? "group" : "user")
      + "&thread_id=" + encodeURIComponent(target.id));
    if (seq !== threadSeq) return;
    const map = {};
    for (const f of (data.files || [])) map[String(f.msg_id)] = f;
    _threadFiles = map;
  } catch (e) { /* giu map cu; nut tai chi an khi co ban ghi */ }
}

async function redownloadFile(m) {
  if (!currentThread || !m || !m.id) return;
  const notice = $("chat-notice");
  try {
    const r = await api("/api/file/redownload", "POST", {
      thread_type: currentThread.type === "group" ? "group" : "user",
      thread_id: currentThread.id, msg_id: m.id });
    if (r.error) {
      notice.hidden = false;
      notice.textContent = "Tải lại lỗi: " + errText(r.error);
      return;
    }
    await refreshThreadFiles();
    renderMessages(chatRenderedMessages());
  } catch (e) {
    notice.hidden = false;
    notice.textContent = "Tải lại lỗi: " + (e && e.message ? e.message : e);
  }
}

// -- chuyen tiep file den sang thread khac (giu ten goc) --------------
let _forwardMsg = null;
function openForwardDialog(m) {
  _forwardMsg = m;
  let ov = document.getElementById("forward-overlay");
  if (!ov) {
    ov = document.createElement("div");
    ov.id = "forward-overlay";
    ov.className = "modal-overlay";
    ov.innerHTML = "";
    const box = document.createElement("div");
    box.className = "modal-box";
    const title = document.createElement("div");
    title.className = "modal-title";
    title.textContent = "Chuyển tiếp file";
    box.appendChild(title);
    const name = document.createElement("div");
    name.id = "forward-name";
    name.className = "modal-sub";
    box.appendChild(name);
    const sel = document.createElement("select");
    sel.id = "forward-thread";
    sel.className = "modal-select";
    box.appendChild(sel);
    const row = document.createElement("div");
    row.className = "modal-row";
    const send = document.createElement("button");
    send.type = "button";
    send.className = "btn btn-primary";
    send.textContent = "Gửi";
    send.onclick = () => submitForward();
    const cancel = document.createElement("button");
    cancel.type = "button";
    cancel.className = "btn btn-secondary";
    cancel.textContent = "Hủy";
    cancel.onclick = () => { ov.style.display = "none"; };
    row.appendChild(send);
    row.appendChild(cancel);
    box.appendChild(row);
    const err = document.createElement("div");
    err.id = "forward-error";
    err.className = "modal-err";
    box.appendChild(err);
    ov.appendChild(box);
    document.body.appendChild(ov);
  }
  document.getElementById("forward-name").textContent =
    "File: " + (m.file_name || m.text || "");
  document.getElementById("forward-error").textContent = "";
  ov.style.display = "flex";
  _loadForwardThreads();
}
async function _loadForwardThreads() {
  const sel = document.getElementById("forward-thread");
  sel.innerHTML = "";
  try {
    const data = await api("/api/inbox/summary");
    for (const t of (data.threads || [])) {
      const opt = document.createElement("option");
      opt.value = (t.type === "group" ? "group" : "user") + ":" + t.thread_id;
      opt.textContent = displayName({ thread_id: t.thread_id, type: t.thread_type || t.type, name: t.name, stranger: t.stranger })
        + ((t.last && t.last.text) ? " — " + t.last.text.slice(0, 40) : "");
      sel.appendChild(opt);
    }
  } catch (e) { /* de trong: user nhap tay o duoi */ }
  if (!sel.children.length) {
    const opt = document.createElement("option");
    opt.value = "";
    opt.textContent = "Chưa có đoạn chat nào — hãy nhắn trước một tin rồi chuyển tiếp";
    sel.appendChild(opt);
  }
}
async function submitForward() {
  if (!_forwardMsg || !currentThread) return;
  const sel = document.getElementById("forward-thread");
  const errEl = document.getElementById("forward-error");
  const val = sel.value || "";
  const parts = val.split(":");
  if (parts.length < 2 || !parts[1]) {
    errEl.textContent = "Chưa chọn đoạn chat đích.";
    return;
  }
  const r = await api("/api/file/forward", "POST", {
    thread_type: currentThread.type === "group" ? "group" : "user",
    thread_id: currentThread.id, msg_id: _forwardMsg.id,
    to_thread_type: parts[0], to_thread_id: parts.slice(1).join(":") });
  if (r.error) {
    errEl.textContent = "Chuyển tiếp lỗi: " + errText(r.error);
    return;
  }
  document.getElementById("forward-overlay").style.display = "none";
  const notice = $("chat-notice");
  notice.hidden = false;
  notice.textContent = "Đã chuyển tiếp file “" + (r.file_name || "") + "”.";
}

function bubbleText(m) {
  const out = m.direction === "out" || m.sender_id === "me";
  if (m.kind === "file") {
    const size = fmtFileSize(m.file_size);
    const name = m.file_name || m.text || "File";
    if (out) return "Đã gửi file: " + name + (size ? " (" + size + ")" : "");
    return "📎 " + name + (size ? " (" + size + ")" : "");
  }
  if (m.kind === "photo") {
    if (out) return "Đã gửi ảnh" + (m.file_name ? ": " + m.file_name : "");
    return "📷 Ảnh" + (m.file_name ? ": " + m.file_name : "");
  }
  if (m.kind === "voice") return "Đã gửi tin nhắn thoại" + (m.file_name ? ": " + m.file_name : "") + " (thu tại trình duyệt)";
  return m.text || "";
}

// ---- Thẻ bình chọn trong khung chat -----------------------------------------------------------------------------------------------------
// Tin bình chọn chỉ là sự kiện hệ thống (group.poll: tạo mới / tham gia / đổi phiếu); phương án và số phiếu lấy từ danh sách bình chọn của nhóm.
// Mỗi bình chọn chỉ vẽ MỘT thẻ, ở sự kiện mới nhất của nó, để chuỗi sự kiện «X tham gia cuộc bình chọn» không dựng nhiều thẻ trùng.
function pollCardModel(poll) {
  const opts = (poll && poll.options) || [];
  const total = opts.reduce((n, o) => n + (Number(o.votes) || 0), 0);
  const top = opts.reduce((n, o) => Math.max(n, Number(o.votes) || 0), 0);
  const flags = [];
  if (poll && poll.closed) flags.push("Đã đóng");
  if (poll && poll.anonymous) flags.push("Ẩn danh");
  if (poll && poll.multi) flags.push("Chọn nhiều phương án");
  return {
    question: (poll && poll.question) || "(không có câu hỏi)",
    summary: (poll && Number(poll.num_vote) >= 0 && poll.num_vote !== undefined ? Number(poll.num_vote) : total) + " người đã bình chọn",
    flags,
    canVote: !!poll && !poll.closed,
    multi: !!(poll && poll.multi),
    rows: opts.map((o) => ({
      id: String(o.option_id), content: o.content || "", votes: Number(o.votes) || 0,
      pct: top > 0 ? Math.round(((Number(o.votes) || 0) / top) * 100) : 0,
      leader: top > 0 && (Number(o.votes) || 0) === top,
    })),
  };
}

function lastPollEventIndexes(messages) {
  const last = {};
  (messages || []).forEach((m, i) => { if (m.kind === "system" && m.poll_id) last[m.poll_id] = i; });
  return last;
}

async function renderPollCard(card, gid, pollId) {
  card.textContent = "Đang tải bình chọn…";
  try {
    const r = await api("/api/group/" + encodeURIComponent(gid) + "/polls");
    const poll = (r.polls || []).find((p) => String(p.poll_id) === String(pollId));
    if (!poll) { card.textContent = "Không xem được chi tiết bình chọn này (đã bị xoá hoặc chưa tải được)."; return; }
    drawPollCard(card, gid, poll);
  } catch (e) {
    card.textContent = "Không tải được bình chọn: " + (e.message || e);
  }
}

function drawPollCard(card, gid, poll) {
  const mdl = pollCardModel(poll);
  card.innerHTML = "";
  const title = document.createElement("div");
  title.className = "poll-q"; title.textContent = mdl.question;
  const sub = document.createElement("div");
  sub.className = "poll-sub"; sub.textContent = [mdl.summary].concat(mdl.flags).join(" · ");
  card.appendChild(title); card.appendChild(sub);
  mdl.rows.forEach((row) => {
    const line = document.createElement("div");
    line.className = "poll-opt" + (row.leader ? " leader" : "");
    const bar = document.createElement("div");
    bar.className = "poll-bar"; bar.style.width = row.pct + "%";
    const label = document.createElement("span");
    label.className = "poll-label"; label.textContent = row.content;
    const cnt = document.createElement("span");
    cnt.className = "poll-count"; cnt.textContent = String(row.votes);
    line.appendChild(bar); line.appendChild(label); line.appendChild(cnt);
    card.appendChild(line);
  });
  if (!mdl.canVote) return;
  const btn = document.createElement("button");
  btn.type = "button"; btn.className = "poll-change"; btn.textContent = "Đổi bình chọn";
  btn.onclick = () => {
    card.innerHTML = "";
    card.appendChild(title);
    const form = document.createElement("div");
    form.className = "poll-form";
    mdl.rows.forEach((row) => {
      const lab = document.createElement("label");
      const inp = document.createElement("input");
      inp.type = mdl.multi ? "checkbox" : "radio"; inp.name = "poll-" + poll.poll_id; inp.value = row.id;
      lab.appendChild(inp); lab.appendChild(document.createTextNode(" " + row.content));
      form.appendChild(lab);
    });
    const ok = document.createElement("button");
    ok.type = "button"; ok.textContent = "Gửi phiếu";
    const msg = document.createElement("div");
    msg.className = "poll-sub";
    ok.onclick = async () => {
      const ids = Array.from(form.querySelectorAll("input")).filter((i) => i.checked).map((i) => i.value);
      if (!ids.length) { msg.textContent = "Hãy chọn ít nhất một phương án."; return; }
      ok.disabled = true; msg.textContent = "Đang gửi…";
      try {
        const res = await api("/api/svc/vote_poll", "POST", { poll_id: String(poll.poll_id), option_ids: ids.join(",") });
        if (res && res.error) { msg.textContent = errText(res.error); ok.disabled = false; return; }
        renderPollCard(card, gid, poll.poll_id);
      } catch (e) { msg.textContent = "Lỗi: " + (e.message || e); ok.disabled = false; }
    };
    card.appendChild(form); card.appendChild(ok); card.appendChild(msg);
  };
  card.appendChild(btn);
}

function msgRichness(m) {
  if (!m) return -1;
  let s = 0;
  if (m.recalled) s += 120;
  if (m.localUrl) s += 110;
  const c = m.raw && m.raw.content;
  if (m.file_url || (c && typeof c === "object" && (c.href || c.hd))) s += 100;
  if (m.thumb_url || (c && typeof c === "object" && c.thumb)) s += 40;
  if (c && typeof c === "object") s += 30;
  if (m.raw && (m.raw.extraData || m.raw.actionId || m.raw.cmd)) s += 20;
  if (m.direction === "out" || m.sender_id === "me") s += 10;
  return s;
}
function dedupMessages(messages) {
  if (!Array.isArray(messages)) return [];
  if (messages.length < 2) return messages;
  const seen = new Set();
  let hasDup = false;
  for (const m of messages) {
    if (!m) continue;
    const key = m.kind === "system" ? String(m.id || "") : String(m.id || m.client_id || "");
    if (!key) continue;
    if (seen.has(key)) { hasDup = true; break; }
    seen.add(key);
  }
  if (!hasDup) return messages;
  const out = [];
  const byId = new Map();
  for (const m of messages) {
    if (!m) continue;
    const key = m.kind === "system" ? String(m.id || "") : String(m.id || m.client_id || "");
    if (!key) { out.push(m); continue; }
    const idx = byId.get(key);
    if (idx === undefined) {
      byId.set(key, out.length);
      out.push(m);
    } else {
      const prev = out[idx];
      if (m.recalled || (!prev.recalled && msgRichness(m) > msgRichness(prev))) {
        const winner = Object.assign({}, m);
        if (!winner.localUrl && prev.localUrl) winner.localUrl = prev.localUrl;
        if (!winner.recalled) {
          if (!winner.file_url && prev.file_url) winner.file_url = prev.file_url;
          if (!winner.thumb_url && prev.thumb_url) winner.thumb_url = prev.thumb_url;
        }
        out[idx] = winner;
      } else if (!prev.localUrl && m.localUrl) {
        out[idx] = Object.assign({}, prev, { localUrl: m.localUrl });
      }
    }
  }
  return out;
}
function renderMessages(messages) {
  messages = dedupMessages(messages);
  const box = $("chat-history");
  box.innerHTML = "";
  const lastPoll = lastPollEventIndexes(messages);
  (messages || []).forEach((m, idx) => {
    if (m.kind === "system") {          // su kien nhom (binh chon moi...), sticker, thu hoi: dong ghi chu o giua, khong phai bong bong
      const note = document.createElement("div");
      note.className = "bubble-system";
      note.textContent = m.text || "";
      box.appendChild(note);
      if (m.poll_id && lastPoll[m.poll_id] === idx && currentThread && currentThread.type === "group") {
        const card = document.createElement("div");
        card.className = "poll-card";
        box.appendChild(card);
        renderPollCard(card, currentThread.id, m.poll_id);
      }
      return;
    }
    const out = m.direction === "out" || m.sender_id === "me";
    const div = document.createElement("div");
    div.className = "bubble " + (out ? "bubble-out" : "bubble-in");
    if (!out && currentThread.type === "group" && (Boolean(m.sender_name) || Boolean(m.sender_id))) {
      const who = document.createElement("div");
      who.className = "bubble-who";
      who.textContent = displayName({ id: m.sender_id, name: m.sender_name, type: "user", inGroup: true });
      div.appendChild(who);
    }
    const rec = fileRecord(m);
    const imgUrl = m.kind === "photo"
      ? (m.localUrl
        || (rec && rec.status === "downloaded" ? fileDownloadUrl(m) : ""))
      : "";
    if (imgUrl) {
      // Anh vua gui (localUrl = blob URL cua file vua chon) hien
      // dang hinh thay vi chu "Da gui anh: <ten file>". Anh den
      // da tai ve dia cung hien dang hinh qua /api/file/download.
      // Khong co URL (tai lai lich su / anh den chua tai xong)
      // thi ve the file o duoi thay vi bong bong trong.
      const img = document.createElement("img");
      img.className = "bubble-img";
      img.src = imgUrl;
      img.alt = m.file_name || "Ảnh đã gửi";
      div.appendChild(img);
    } else if (!out && (m.kind === "file" || m.kind === "photo")) {
      // The file den: ten goc + kich thuoc + nut Tai xuong /
      // Chuyen tiep (khi da tai ve dia) hoac trang thai tai.
      const card = document.createElement("div");
      card.className = "bubble-file";
      const nameEl = document.createElement("div");
      nameEl.className = "bubble-file-name";
      const size = fmtFileSize(m.file_size);
      nameEl.textContent = (m.kind === "file" ? "📎 " : "📷 ")
        + (m.file_name || m.text || "File đính kèm")
        + (size ? " (" + size + ")" : "");
      card.appendChild(nameEl);
      const actions = document.createElement("div");
      actions.className = "bubble-actions";
      if (rec && rec.status === "downloaded") {
        const a = document.createElement("a");
        a.className = "btn-text";
        const dlUrl = fileDownloadUrl(m);
        a.href = dlUrl;
        a.textContent = "Tải xuống";
        a.onclick = async (e) => {
          if (e && e.preventDefault) e.preventDefault();
          const notice = $("chat-notice");
          try {
            const r = await fetch(dlUrl);
            if (!r.ok) {
              let msg = "HTTP " + r.status;
              try {
                const d = await r.json();
                if (d && d.error) msg = d.error;
              } catch (err) {}
              notice.hidden = false;
              notice.textContent = "Tải xuống lỗi: " + msg;
              return;
            }
            const blob = await r.blob();
            const blobUrl = URL.createObjectURL(blob);
            const tmp = document.createElement("a");
            tmp.href = blobUrl;
            tmp.download = m.file_name || m.text || "file";
            tmp.style.display = "none";
            document.body.appendChild(tmp);
            tmp.click();
            if (tmp.remove) tmp.remove();
            setTimeout(() => {
              try { URL.revokeObjectURL(blobUrl); } catch (err) {}
            }, 10000);
          } catch (err) {
            notice.hidden = false;
            notice.textContent = "Tải xuống lỗi: " + (err && err.message ? err.message : err);
          }
        };
        actions.appendChild(a);
        const fwd = document.createElement("button");
        fwd.className = "btn-text";
        fwd.textContent = "Chuyển tiếp";
        fwd.onclick = () => openForwardDialog(m);
        actions.appendChild(fwd);
      } else if (rec && rec.status === "failed") {
        const err = document.createElement("span");
        err.className = "bubble-file-err";
        err.textContent = "Tải lỗi: " + (errText(rec.error) || "không rõ");
        actions.appendChild(err);
        const retry = document.createElement("button");
        retry.className = "btn-text";
        retry.textContent = "Tải lại";
        retry.onclick = () => redownloadFile(m);
        actions.appendChild(retry);
      } else if (m.file_url) {
        const wait = document.createElement("span");
        wait.className = "bubble-file-wait";
        wait.textContent = "Đang tải về…";
        actions.appendChild(wait);
      } else {
        const none = document.createElement("span");
        none.className = "bubble-file-wait";
        none.textContent = "Không có đường dẫn tải";
        actions.appendChild(none);
      }
      card.appendChild(actions);
      div.appendChild(card);
    } else {
      const text = document.createElement("div");
      text.className = "bubble-text";
      text.textContent = bubbleText(m);
      div.appendChild(text);
    }
    if (m.time) {
      const meta = document.createElement("div");
      meta.className = "bubble-meta";
      meta.textContent = fmtTime(m.time);
      div.appendChild(meta);
    }
    box.appendChild(div);
  });
  box.scrollTop = box.scrollHeight;
  const empty = $("chat-empty");
  if (!messages || messages.length === 0) {
    empty.hidden = false;
    empty.textContent = currentThread.type === "group"
      ? "Chưa có tin nhắn nào trong nhóm này."
      : "Chưa có tin nhắn nào trong phiên này.";
  } else {
    empty.hidden = true;
  }
}

async function loadThreadHistory() {
  const target = currentThread;
  if (!target) return;
  const seq = threadSeq;
  const param = "?type=" + (target.type === "group" ? "group" : "user");
  const notice = $("chat-notice");
  // Mo thread: lay lai trang thai sync that de chan khung chat
  // khong giu cau cu tu luc load trang (kenh co the vua mo
  // duoc nho vong retry nen / nut "Thu ket noi lai").
  try {
    const st = await api("/api/status");
    if (seq !== threadSeq) return;
    updateSyncNote(st.sync);
  } catch (e) { if (seq !== threadSeq) return; /* giu cau hien tai; lich su van tai ben duoi */ }
  try {
    const data = await api("/api/thread/" + encodeURIComponent(target.id)
      + "/history" + param + "&count=50");
    if (seq !== threadSeq) return;
    if (data.error) {
      notice.hidden = false;
      notice.textContent = "Lỗi tải lịch sử: " + errText(data.error);
      renderMessages([]);
      return;
    }
    if (_lastSendError && String(_lastSendError.threadId) === String(target.id)) {
      // Loi gui vua hien o chinh thread nay thang thong bao lich
      // su: mo lai thread khong duoc xoa banner loi (loi cam
      // 07/11 — user gui anh loi, mo lai doan chat de goi thi
      // banner bien mat, tuong la khong co loi gi).
      notice.hidden = false;
      notice.textContent = _lastSendError.text;
    } else if (data.notice) {
      notice.hidden = false;
      notice.textContent = data.notice;
    } else {
      notice.hidden = true;
    }
    // File cua thread (de bong bong file hien nut Tai xuong /
    // Chuyen tiep): lay truoc khi ve lan dau.
    await refreshThreadFiles(seq, target);
    if (seq !== threadSeq) return;
    revokeLocalPhotoUrls();
    renderMessages(data.messages || []);
    // Mo thread = da doc: server da xoa unread; cap nhat lai huy
    // hieu o thread list (khong doi lan refresh 15 giay).
    refreshInboxSummary();
    // Mark read (best effort): only ids we actually saw, never "me".
    const ids = (data.messages || [])
      .map((m) => m.id).filter((id) => id && id !== "me");
    if (ids.length) {
      api("/api/thread/" + encodeURIComponent(target.id) + "/seen",
        "POST", { type: target.type === "group" ? "group" : "user", msg_ids: ids })
        .catch(() => {});
    }
  } catch (e) {
    if (seq !== threadSeq) return;
    notice.hidden = false;
    notice.textContent = "Lỗi tải lịch sử: " + (e && e.message ? e.message : e);
    renderMessages([]);
  }
}

// -- Tra loi (quote) + Thu hoi tin: nhu Ralo PC. Dung dich vu san co cua app: /api/svc/quote_message, /api/svc/undo_message. --
// Chi tin CHU (kind text) moi tra loi duoc: kieu tin khac (anh, file...) can ma qmsgType rieng chua xac minh. Thu hoi can ca msgId lan
// cliMsgId cua tin goc (co o tin da dong bo tu Ralo; tin vua gui tu day chua co thi khong hien nut — tai lai lich su de thay).
let _replyTo = null;
function msgRaw(m) { return (m && m.raw && typeof m.raw === "object") ? m.raw : {}; }
function canReply(m) {
  const raw = msgRaw(m);
  return !!(m && m.id && (m.kind || "text") === "text" && raw.cliMsgId && (raw.uidFrom || m.sender_id));
}
function canUndo(m) {
  const raw = msgRaw(m);
  const out = m && (m.direction === "out" || m.sender_id === "me");
  return !!(out && (m.kind || "text") !== "system" && raw.msgId && raw.cliMsgId);
}
// Cam xuc nhanh: bang icon cua app (services.REACTION_ICONS, khop bundle Ralo PC); 'like' da thu that, cac icon khac cung endpoint.
const QUICK_REACTIONS = [["like", "👍"], ["heart", "❤️"], ["haha", "😆"], ["wow", "😮"], ["cry", "😢"], ["angry", "😡"]];
function canReact(m) {
  const raw = msgRaw(m);
  return !!(m && m.kind !== "system" && raw.msgId && raw.cliMsgId);
}
async function sendReaction(m, icon, picker) {
  const raw = msgRaw(m);
  const r = await api("/api/svc/add_reaction", "POST", Object.assign(threadParams(), {
    icon: icon, msg_id: String(raw.msgId), cli_msg_id: String(raw.cliMsgId),
  }));
  if (r && r.error) {
    $("chat-notice").hidden = false;
    $("chat-notice").textContent = "Lỗi thả cảm xúc: " + errText(r.error);
    return;
  }
  $("chat-notice").hidden = true;
  if (picker) picker.hidden = true;
}
function replyBar() {
  let bar = document.getElementById("chat-reply-bar");
  if (bar) return bar;
  bar = document.createElement("div");
  bar.id = "chat-reply-bar";
  bar.className = "reply-bar";
  bar.hidden = true;
  const anchor = $("chat-rec-state");
  anchor.parentNode.insertBefore(bar, anchor);
  return bar;
}
function setReplyTo(m) {
  _replyTo = m || null;
  const bar = replyBar();
  bar.innerHTML = "";
  if (!_replyTo) { bar.hidden = true; return; }
  const label = document.createElement("span");
  const who = _replyTo.sender_name || (currentThread && currentThread.name) || "";
  label.textContent = "Trả lời" + (who ? " " + who : "") + ": " + String(_replyTo.text || "").slice(0, 80);
  const x = document.createElement("button");
  x.type = "button"; x.className = "btn-text"; x.textContent = "✕ Bỏ"; x.onclick = () => setReplyTo(null);
  bar.appendChild(label); bar.appendChild(x);
  bar.hidden = false;
  $("chat-input").focus();
}
function threadParams() { return { thread_id: String(currentThread.id), type: currentThread.type === "group" ? "group" : "user" }; }
async function sendReply(text, input, targetArg) {
  const target = targetArg || (currentThread ? { id: currentThread.id, type: currentThread.type } : null);
  if (!target) return;
  const m = _replyTo, raw = msgRaw(m);
  const params = { thread_id: String(target.id), type: target.type === "group" ? "group" : "user" };
  try {
    const r = await api("/api/svc/quote_message", "POST", Object.assign(params, {
      text: text, msg_id: String(m.id), qmsg_owner: String(raw.uidFrom || m.sender_id), qmsg_cli_id: String(raw.cliMsgId),
      qmsg_type: 1, qmsg_ts: Number(raw.ts || 0) || 0, qmsg: String(m.text || ""),
    }));
    const sameThread = Boolean(currentThread && String(currentThread.id) === String(target.id));
    if (r && r.error) {
      if (sameThread) {
        $("chat-notice").hidden = false;
        $("chat-notice").textContent = "Lỗi trả lời: " + errText(r.error);
        input.value = text;
      }
      return;
    }
    if (sameThread) {
      setReplyTo(null);
      $("chat-notice").hidden = true;
      await loadThreadHistory();
    }
  } catch (e) {
    if (currentThread && String(currentThread.id) === String(target.id)) {
      $("chat-notice").hidden = false;
      $("chat-notice").textContent = "Lỗi trả lời: " + (e && e.message ? e.message : e);
      input.value = text;
    }
  }
}
async function undoMessage(m) {
  if (!currentThread || !(await uiConfirm("Thu hồi tin này? Người nhận sẽ thấy tin đã bị thu hồi."))) return;
  const raw = msgRaw(m);
  const r = await api("/api/svc/undo_message", "POST", Object.assign(threadParams(), { msg_id: String(raw.msgId), cli_msg_id: String(raw.cliMsgId) }));
  if (r && r.error) {
    $("chat-notice").hidden = false;
    $("chat-notice").textContent = "Lỗi thu hồi: " + errText(r.error);
    return;
  }
  $("chat-notice").hidden = true;
  await loadThreadHistory();
}
function decorateBubbles(messages) {
  const bubbles = Array.from($("chat-history").querySelectorAll(".bubble"));
  const shown = (messages || []).filter((m) => m.kind !== "system");        // moi tin khong phai he thong ve dung mot .bubble, cung thu tu
  if (bubbles.length !== shown.length) return;                                // lech (vd. dang cap nhat): khong gan nut con hon gan nham
  shown.forEach((m, i) => {
    const wantReply = canReply(m), wantUndo = canUndo(m), wantReact = canReact(m);
    if (!wantReply && !wantUndo && !wantReact) return;
    const row = document.createElement("div");
    row.className = "bubble-actions bubble-act";
    if (wantReact) {
      const picker = document.createElement("span");
      picker.className = "react-picker";
      picker.hidden = true;
      QUICK_REACTIONS.forEach(([icon, emoji]) => {
        const e = document.createElement("button");
        e.type = "button"; e.className = "btn-text"; e.textContent = emoji; e.title = icon;
        e.onclick = () => sendReaction(m, icon, picker);
        picker.appendChild(e);
      });
      const b = document.createElement("button");
      b.type = "button"; b.className = "btn-text"; b.textContent = "Cảm xúc"; b.onclick = () => { picker.hidden = !picker.hidden; };
      row.appendChild(b);
      row.appendChild(picker);
    }
    if (wantReply) {
      const b = document.createElement("button");
      b.type = "button"; b.className = "btn-text"; b.textContent = "Trả lời"; b.onclick = () => setReplyTo(m);
      row.appendChild(b);
    }
    if (wantUndo) {
      const b = document.createElement("button");
      b.type = "button"; b.className = "btn-text"; b.textContent = "Thu hồi"; b.onclick = () => undoMessage(m);
      row.appendChild(b);
    }
    bubbles[i].appendChild(row);
  });
}

async function sendChatText() {
  if (!currentThread) return;
  const target = { id: currentThread.id, type: currentThread.type };
  const input = $("chat-input");
  const text = input.value.trim();
  if (!text) return;
  input.value = "";
  if (_replyTo) return sendReply(text, input, target);                                // dang tra loi mot tin: gui kieu quote
  try {
    const r = await api("/api/thread/" + encodeURIComponent(target.id) + "/send",
      "POST", { type: target.type === "group" ? "group" : "user", message: text });
    const sameThread = Boolean(currentThread && String(currentThread.id) === String(target.id));
    if (r && r.error) {
      if (r.partial) {
        const sentMsgs = Array.isArray(r.sent) ? r.sent.filter(Boolean) : [];
        if (sameThread && sentMsgs.length) {
          const box = $("chat-history");
          const cur = Array.from(box.querySelectorAll(".bubble")).length;
          if (cur === 0) $("chat-empty").hidden = true;
          renderMessages([...chatRenderedMessages(), ...sentMsgs]);
        }
        const sentParts = Number(r.sent_parts) || sentMsgs.length;
        const totalParts = Number(r.parts) || 0;
        const partLabel = totalParts > 0
          ? ("Đã gửi " + sentParts + "/" + totalParts + " đoạn, phần còn lại bị lỗi: ")
          : "Đã gửi một phần, phần còn lại bị lỗi: ";
        const errMsg = partLabel + errText(r.error);
        if (sameThread) {
          $("chat-notice").hidden = false;
          $("chat-notice").textContent = errMsg;
          input.value = typeof r.remaining === "string" ? r.remaining : "";
        }
        _setSendError(errMsg, target.id);
        return;
      }
      if (sameThread) {
        $("chat-notice").hidden = false;
        $("chat-notice").textContent = "Lỗi gửi tin: " + errText(r.error);
        input.value = text;
      }
      _setSendError("Lỗi gửi tin: " + errText(r.error), target.id);
      return;
    }
    // The message just sent shows at once (local echo from the server).
    if (r && r.message) {
      _setSendError(null, target.id);
      if (sameThread) {
        $("chat-notice").hidden = true;
        const box = $("chat-history");
        const cur = Array.from(box.querySelectorAll(".bubble")).length;
        if (cur === 0) $("chat-empty").hidden = true;
        renderMessages([...chatRenderedMessages(), r.message]);
      }
    }
  } catch (e) {
    const errText = e && e.message ? e.message : String(e);
    if (currentThread && String(currentThread.id) === String(target.id)) {
      $("chat-notice").hidden = false;
      $("chat-notice").textContent = "Lỗi gửi tin: " + errText;
      input.value = text;
    }
    _setSendError("Lỗi gửi tin: " + errText, target.id);
  }
}

let _rendered = [];
function chatRenderedMessages() { return _rendered; }
// Keep the rendered list so a just-sent message can be appended
// without refetching history (refetching group history on every
// send would cost a Ralo call each time). Also tracks the newest
// rendered timestamp — the /updates poll asks only for newer.
const _renderMessagesOrig = renderMessages;
renderMessages = function (messages) {
  _rendered = dedupMessages(messages || []);
  for (const m of _rendered) {
    if (m.time && m.time > chatLastTime) chatLastTime = m.time;
  }
  _renderMessagesOrig(_rendered);
  decorateBubbles(_rendered);
};

// -- dinh kem file/anh: phan loai + gioi han theo Node.js (zalobot) --
// Chi jpg/jpeg/png/webp moi gui duong anh (EXT_ALBUM cua
// utils/sendImages.js); gif/heic/bmp/svg/... gui dang tep dinh kem
// (zca-js xep ext la vao "others"). Ralo khong nhan file rong —
// case live 23:00 +07 (iptv-udpxy.m3u, 0 byte) truoc day gui thang
// 0 byte sang Ralo roi khong co phan hoi hien ra.
const PHOTO_EXTS = ["jpg", "jpeg", "png", "webp"];
const MAX_FILE_BYTES = 100 * 1024 * 1024; // gioi han server hien tai
const MAX_PHOTO_BYTES = 25 * 1024 * 1024; // cap saveImage cua Node.js
function attachExt(name) {
  const n = String(name || "");
  const i = n.lastIndexOf(".");
  if (i < 0) return "";
  return n.slice(i + 1).toLowerCase();
}
function isPhotoFile(file) {
  const ext = attachExt(file.name);
  if (ext) return PHOTO_EXTS.indexOf(ext) !== -1;
  return ["image/jpeg", "image/png", "image/webp"].indexOf(
    (file.type || "").toLowerCase()) !== -1;
}
function attachNotice(msg) {
  const el = $("chat-notice");
  el.hidden = false;
  el.textContent = msg;
}
// Loi gui gan nhat theo thread — loadThreadHistory khong duoc xoa
// banner loi khi mo lai thread (loi cam 07/11: banner hien roi
// bien mat khi user mo lai doan chat de goi). Luu kem thread id de
// loi cua thread nay khong hien sang thread khac; xoa khi gui
// thanh cong o chinh thread do.
let _lastSendError = null; // { threadId, text } | null
function _setSendError(text, threadId) {
  const tid = threadId !== undefined ? threadId : (currentThread && currentThread.id);
  if (!text) {
    if (!threadId || (_lastSendError && String(_lastSendError.threadId) === String(tid))) {
      _lastSendError = null;
    }
    return;
  }
  _lastSendError = { threadId: tid, text };
}
// Kiem tra truoc khi gui: tra ve loi tieng Viet cu the, "" neu dat.
function attachCheck(file) {
  if (!file) return "Chưa chọn file để gửi.";
  if (!file.name) return "File không có tên — hãy chọn file khác.";
  if (!file.size) {
    return "File “" + file.name + "” rỗng (0 byte) — Zalo không nhận "
      + "file rỗng, hãy chọn file khác.";
  }
  if (isPhotoFile(file) && file.size > MAX_PHOTO_BYTES) {
    return "Ảnh “" + file.name + "” quá lớn ("
      + (file.size / 1048576).toFixed(1)
      + " MB > 25 MB) — hãy nén nhỏ ảnh trước khi gửi.";
  }
  if (!isPhotoFile(file) && file.size > MAX_FILE_BYTES) {
    return "File “" + file.name + "” quá lớn ("
      + (file.size / 1048576).toFixed(1)
      + " MB > 100 MB).";
  }
  return "";
}

// -- gom nhom anh: client PC that gom nhieu anh chon mot luc
// bang cach gan chung mot bundle vao params tung anh (bundle
// _sendPhoto: t.photoBundle && Object.assign(h, t.photoBundle);
// file-input handler tao bundle khi chon >1 anh khong-phai-gif).
// groupLayoutId = epoch-ms tang don dieu (E.a.next(): lay gio
// server, neu <= lan truoc thi +1) — duy nhat moi batch; ben nhan
// gom cac message cung group_layout_id thanh mot album. Anh don
// khong kem field nhom; GIF di duong file, khong dem.
let _lastGroupLayoutId = 0;
function nextGroupLayoutId() {
  const now = Date.now();
  _lastGroupLayoutId = Math.max(now, _lastGroupLayoutId + 1);
  return String(_lastGroupLayoutId);
}

async function sendChatFile(file, photoBundle, targetArg, keepDisabled) {
  // Tra ve {ok, error} de luong gui nhieu file (sendChatFiles) tong
  // hop duoc; hanh vi hien thi (notice) giu nguyen nhu cu.
  // photoBundle (neu co): {groupLayoutId, totalItemInGroup,
  // isGroupLayout, idInGroup} — chi cho anh trong batch >1 anh,
  // gui kem FormData de server merge vao params 11152/11164.
  const target = targetArg || (currentThread ? { id: currentThread.id, type: currentThread.type } : null);
  if (!target) {
    attachNotice("Chưa mở đoạn chat nào — hãy chọn một cuộc trò chuyện rồi gửi file.");
    return { ok: false, error: "Chưa mở đoạn chat nào." };
  }
  const sameThreadNow = () => Boolean(currentThread && String(currentThread.id) === String(target.id));
  const bad = attachCheck(file);
  if (bad) { if (sameThreadNow()) attachNotice(bad); return { ok: false, error: bad }; }
  const btn = $("btn-chat-attach");
  btn.disabled = true;
  if (sameThreadNow()) attachNotice("Đang gửi file “" + file.name + "”…");
  try {
    const form = new FormData();
    form.append("type", target.type === "group" ? "group" : "user");
    const isPhoto = isPhotoFile(file);
    form.append("kind", isPhoto ? "photo" : "file");
    if (isPhoto) {
      // Real photo send carries width/height (11152/11164 params).
      const dims = await new Promise((resolve) => {
        const img = new Image();
        let done = false;
        let probeTimer = null;
        const probeUrl = (typeof URL !== "undefined" && URL.createObjectURL) ? URL.createObjectURL(file) : "";
        const finish = (d) => {
          if (done) return;
          done = true;
          if (probeTimer) clearTimeout(probeTimer);
          if (probeUrl && typeof URL !== "undefined" && URL.revokeObjectURL) {
            try { URL.revokeObjectURL(probeUrl); } catch (e) {}
          }
          resolve(d);
        };
        img.onload = () => finish({ w: img.naturalWidth, h: img.naturalHeight });
        img.onerror = () => finish({ w: 0, h: 0 });
        probeTimer = setTimeout(() => finish({ w: 0, h: 0 }), IMAGE_DIMS_TIMEOUT_MS);
        if (probeUrl) img.src = probeUrl;
        else finish({ w: 0, h: 0 });
      });
      form.append("width", String(dims.w));
      form.append("height", String(dims.h));
      if (photoBundle) {
        form.append("groupLayoutId", photoBundle.groupLayoutId);
        form.append("totalItemInGroup", String(photoBundle.totalItemInGroup));
        form.append("isGroupLayout", String(photoBundle.isGroupLayout));
        form.append("idInGroup", String(photoBundle.idInGroup));
      }
    }
    form.append("file", file, file.name);
    const r = await apiForm("/api/thread/" + encodeURIComponent(target.id) + "/sendfile", form);
    const same = sameThreadNow();
    if (r && r.error) {
      if (same) attachNotice("Lỗi gửi file: " + errText(r.error));
      _setSendError("Lỗi gửi file: " + errText(r.error), target.id);
      return { ok: false, error: r.error };
    }
    if (r && r.message) {
      if (same) $("chat-notice").hidden = true;
      _setSendError(null, target.id);
      if (same) {
        if (isPhoto && typeof URL !== "undefined" && URL.createObjectURL) {
          // Hien anh vua gui dang hinh, khong phai dang chu "Da gui
          // anh: <ten file>" — blob URL cua file vua chon, chi song
          // trong phien (tai lai lich su thi ve chu nhu cu).
          const u = URL.createObjectURL(file);
          r.message.localUrl = u;
          _localPhotoUrls.add(u);
        }
        renderMessages([...chatRenderedMessages(), r.message]);
      }
      return { ok: true };
    }
    if (same) attachNotice("Máy chủ trả về không rõ kết quả gửi file — hãy mở lại đoạn chat để kiểm tra.");
    _setSendError("Máy chủ trả về không rõ kết quả gửi file — hãy mở lại đoạn chat để kiểm tra.", target.id);
    return { ok: false, error: "Máy chủ trả về không rõ kết quả." };
  } catch (e) {
    // fetch bi tu choi (mat mang / server khong tra loi) hoac tra ve
    // khong phai JSON: truoc day promise reject im lang (onchange
    // khong catch), nguoi dung khong thay gi — gio luon hien loi
    // cu the (loi live 23:00 +07).
    const errText = e && e.message ? e.message : String(e);
    if (sameThreadNow()) {
      attachNotice("Lỗi gửi file: " + errText
        + " — hãy kiểm tra mạng rồi gửi lại.");
    }
    _setSendError("Lỗi gửi file: " + errText
      + " — hãy kiểm tra mạng rồi gửi lại.", target.id);
    return { ok: false, error: errText };
  } finally {
    if (!keepDisabled) btn.disabled = false;
  }
}

// -- gui nhieu file mot luc: client PC that gui moi anh/file bang
// mot message rieng (bundle _sendPhoto chi nhan mot fileContent,
// backend send_photo tao clientId moi moi call — khong co endpoint
// gop). Gui lan luot tung file, moi file mot POST sendfile rieng;
// mot file loi khong chan cac file con lai; cuoi cung bao tong ket
// so file da gui + ten file loi. Nhieu anh mot luc van gom thanh
// mot album o ben nhan nho photoBundle chung (xem nextGroupLayoutId):
// dem anh khong-phai-gif, neu >1 thi sinh mot groupLayoutId chung
// cho ca batch, idInGroup 0-based theo thu tu chon; file thuong /
// GIF khong nhan bundle.
async function sendChatFiles(files) {
  const list = Array.prototype.slice.call(files || []);
  if (!list.length) return;
  if (!currentThread) {
    attachNotice("Chưa mở đoạn chat nào — hãy chọn một cuộc trò chuyện rồi gửi file.");
    return;
  }
  const target = { id: currentThread.id, type: currentThread.type };
  if (list.length === 1) { await sendChatFile(list[0], null, target); return; }
  const sameThreadNow = () => Boolean(currentThread && String(currentThread.id) === String(target.id));
  const photoCount = list.filter((f) => isPhotoFile(f)).length;
  const groupLayoutId = photoCount > 1 ? nextGroupLayoutId() : null;
  let photoIndex = 0;
  const btn = $("btn-chat-attach");
  btn.disabled = true;
  let okCount = 0;
  const failed = [];
  try {
    for (let i = 0; i < list.length; i++) {
      const file = list[i];
      if (sameThreadNow()) attachNotice("Đang gửi " + (i + 1) + "/" + list.length + ": “" + file.name + "”…");
      let bundle = null;
      if (groupLayoutId && isPhotoFile(file)) {
        bundle = { groupLayoutId: groupLayoutId,
                   totalItemInGroup: photoCount,
                   isGroupLayout: 1, idInGroup: photoIndex };
        photoIndex++;
      }
      const r = await sendChatFile(file, bundle, target, true);
      if (r && r.ok) okCount++;
      else failed.push({ name: file.name, error: (r && r.error) || "không rõ lỗi" });
    }
  } finally {
    btn.disabled = false;
  }
  const same = sameThreadNow();
  const failedText = failed.map((f) => "“" + f.name + "” (" + errText(f.error) + ")").join(", ");
  if (failed.length === 0) {
    if (same) attachNotice("Đã gửi " + okCount + "/" + list.length + " file.");
    _setSendError(null, target.id);
  } else if (okCount === 0) {
    if (same) attachNotice("Không gửi được file nào (0/" + list.length + "): " + failedText + ".");
    _setSendError("Không gửi được file nào (0/" + list.length + "): " + failedText + ".", target.id);
  } else {
    if (same) attachNotice("Đã gửi " + okCount + "/" + list.length + " file. Lỗi: " + failedText + ".");
    _setSendError("Đã gửi " + okCount + "/" + list.length + " file. Lỗi: " + failedText + ".", target.id);
  }
}

// -- ghi am: MediaRecorder cua trinh duyet (khong phai ghi am native
// cua Ralo PC) -> gui file da ghi qua duong hai buoc (upload chunked
// 12060/12063 + asyncfile/msg). Chrome thuong cho webm/opus —
// server DOI SANG AAC truoc khi gui (ffmpeg, mono 16 kHz 64 kbps
// ADTS, theo cach Node.js voiceAac.js lam).
// UI chi hien trang thai tung buoc; loi o buoc nao hien ro buoc do,
// khong lam rot ban ghi lang le.
async function toggleRecord() {
  const btn = $("btn-chat-record");
  const state = $("chat-rec-state");
  if (mediaRecorder && mediaRecorder.state === "recording") {
    try { mediaRecorder.stop(); } catch (e) {}
    return;
  }
  if (recStarting) return;
  if (window.isSecureContext === false || !navigator.mediaDevices || !navigator.mediaDevices.getUserMedia || typeof MediaRecorder === "undefined") {
    state.hidden = false;
    state.textContent = window.isSecureContext === false
      ? "Trình duyệt chặn micro trên HTTP thường — chỉ cho phép qua HTTPS (Home Assistant Ingress / reverse proxy) hoặc localhost."
      : "Trình duyệt này không hỗ trợ ghi âm (cần micro + HTTPS/localhost).";
    return;
  }
  if (!currentThread) return;
  const target = { id: currentThread.id, type: currentThread.type };
  let stream = null;
  recStarting = true;
  try {
    stream = await navigator.mediaDevices.getUserMedia({ audio: true });
    const mime = typeof MediaRecorder.isTypeSupported === "function"
      ? (MediaRecorder.isTypeSupported("audio/webm;codecs=opus")
        ? "audio/webm;codecs=opus"
        : (MediaRecorder.isTypeSupported("audio/webm")
          ? "audio/webm"
          : (MediaRecorder.isTypeSupported("audio/mp4") ? "audio/mp4" : "")))
      : "";
    mediaRecorder = new MediaRecorder(stream, mime ? { mimeType: mime } : undefined);
    recChunks = [];
    mediaRecorder.ondataavailable = (e) => { if (e.data && e.data.size) recChunks.push(e.data); };
    mediaRecorder.onstop = async () => {
      clearInterval(recTimer);
      recTimer = null;
      stream.getTracks().forEach((t) => t.stop());
      btn.textContent = "● Ghi âm";
      state.hidden = true;
      if (recDiscard) { recDiscard = false; recChunks = []; return; }
      const recType = mediaRecorder.mimeType || (recChunks[0] && recChunks[0].type) || mime || "audio/webm";
      const blob = new Blob(recChunks, { type: recType });
      recChunks = [];
      if (!blob.size) {
        state.hidden = false;
        state.textContent = "Ghi âm không thu được âm thanh nào — thử lại.";
        return;
      }
      const ext = (blob.type || "").includes("mp4") ? "mp4" : "webm";
      const file = new File([blob], "voice." + ext, { type: blob.type || "audio/webm" });
      const form = new FormData();
      form.append("type", target.type === "group" ? "group" : "user");
      form.append("file", file, file.name);
      // Server doi sang AAC (ffmpeg) roi moi gui qua duong hai
      // buoc — buoc nay co the mat vai giay voi ban ghi dai.
      state.hidden = false;
      state.textContent = "Đang chuyển sang AAC rồi gửi…";
      let r;
      try {
        // 180 giay: server doi sang AAC truoc khi gui nen co the
        // lau hon gui file thuong (apiForm mac dinh 90 giay).
        r = await apiForm("/api/thread/" + encodeURIComponent(target.id) + "/sendvoice", form, 180000);
      } catch (e) {
        state.textContent = "Lỗi gửi tin nhắn thoại: không tới được máy chủ (" + (e && e.message ? e.message : e) + "). Bản ghi vẫn ở trình duyệt — bấm ghi âm lại để gửi.";
        return;
      }
      state.hidden = true;
      const sameThread = Boolean(currentThread && String(currentThread.id) === String(target.id));
      if (r && r.error) {
        if (sameThread) {
          $("chat-notice").hidden = false;
          $("chat-notice").textContent = "Lỗi gửi tin nhắn thoại: " + errText(r.error);
        }
        _setSendError("Lỗi gửi tin nhắn thoại: " + errText(r.error), target.id);
        return;
      }
      if (r && r.message) {
        _setSendError(null, target.id);
        if (sameThread) renderMessages([...chatRenderedMessages(), r.message]);
      }
    };
    mediaRecorder.start();
    btn.textContent = "■ Dừng";
    state.hidden = false;
    const started = Date.now();
    state.textContent = "Đang ghi âm… 00:00";
    let capHit = false;
    recTimer = setInterval(() => {
      if (!capHit && Date.now() - started >= MAX_VOICE_REC_MS) { capHit = true; try { mediaRecorder.stop(); } catch (e) { /* onstop lo dọn */ } }
      const s = Math.floor((Date.now() - started) / 1000);
      state.textContent = "Đang ghi âm… " + String(Math.floor(s / 60)).padStart(2, "0")
        + ":" + String(s % 60).padStart(2, "0") + " — bấm “■ Dừng” để gửi.";
    }, 1000);
  } catch (e) {
    if (stream) stream.getTracks().forEach((t) => t.stop());
    if (recTimer) { clearInterval(recTimer); recTimer = null; }
    state.hidden = false;
    state.textContent = "Không mở được micro: " + (e && e.message ? e.message : e);
  } finally {
    recStarting = false;
  }
}

function onChatInput() {
  // Typing event (11144/11196), throttled: at most once per 4 s
  // while typing, fire-and-forget.
  if (!currentThread) return;
  const now = Date.now();
  if (now - lastTypingAt < 4000) return;
  lastTypingAt = now;
  api("/api/thread/" + encodeURIComponent(currentThread.id) + "/typing",
    "POST", { type: currentThread.type === "group" ? "group" : "user" })
    .catch(() => {});
}

// -- QR flow ---------------------------------------------------------------
async function pollQr(gen, expectedClient) {
  const myGen = gen === undefined ? qrGen : gen;
  const chosen = expectedClient || qrClient;
  let s;
  try { s = await api("/api/qr/status"); } catch (e) { return; }
  if (myGen !== qrGen || !qrClient || (chosen && qrClient !== chosen)) return;
  if (s.client && chosen && s.client !== chosen && s.state !== "idle" && s.state !== "error") return;
  const st = $("qr-status");
  const kind = (s.client === "pc" || chosen === "pc") ? "PC" : (s.client === "web" || chosen === "web") ? "Web" : "";
  if (s.qr_image) {
    $("qr-img").src = s.qr_image;
    $("qr-img").style.display = "";
    $("qr-wait").style.display = "none";
    st.textContent = "Mã QR" + (kind ? " kiểu " + kind : "") + " có hiệu lực khoảng " + (s.countdown || 90) + " giây. Quét bằng app Zalo.";
  }
  if (s.state === "scanned") st.textContent = "Đã quét. Chờ bạn bấm xác nhận trên điện thoại...";
  if (s.state === "done") { stopQrPoll(); qrClient = null; loadMain(); return; }
  if (s.state === "expired") { st.textContent = "Mã đã hết hạn. Lấy mã mới."; $("btn-qr-again").style.display = ""; stopQrPoll(); }
  if (s.state === "rejected") { st.textContent = "Bạn đã từ chối trên điện thoại. Lấy mã mới để thử lại."; $("btn-qr-again").style.display = ""; stopQrPoll(); }
  if (s.state === "rate_limited") { st.textContent = "Tạo mã quá nhanh, chờ " + (s.wait_seconds || 90) + " giây rồi thử lại."; stopQrPoll(); }
  if (s.state === "error") { st.textContent = "Lỗi: " + (errText(s.error) || "?"); $("btn-qr-again").style.display = ""; stopQrPoll(); }
}

function stopQrPoll() {
  if (pollTimer) { clearInterval(pollTimer); pollTimer = null; }
}
function startQr(client) {
  const chosen = (client === "web" || client === "pc") ? client : (qrClient === "web" || qrClient === "pc" ? qrClient : null);
  if (!chosen) {
    $("qr-status").textContent = "Hãy chọn kiểu đăng nhập (Web hoặc PC) trước khi lấy mã QR.";
    return;
  }
  qrClient = chosen;
  qrGen++;
  const myGen = qrGen;
  stopQrPoll();
  $("btn-qr-again").style.display = "none";
  $("qr-status").textContent = "Đang tạo mã QR kiểu " + (chosen === "pc" ? "PC" : "Web") + "...";
  api("/api/qr/new", "POST", { client: chosen }).then((x) => {
    if (myGen !== qrGen || qrClient !== chosen) return;
    if (x && x.error) {
      $("qr-status").textContent = "Lỗi: " + errText(x.error);
      $("btn-qr-again").style.display = "";
      return;
    }
    stopQrPoll();
    pollTimer = setInterval(() => pollQr(myGen, chosen), 3000);
    pollQr(myGen, chosen);
  }).catch((e) => {
    if (myGen !== qrGen || qrClient !== chosen) return;
    $("qr-status").textContent = "Lỗi: " + ((e && e.message) || "lỗi mạng");
    $("btn-qr-again").style.display = "";
  });
}

// -- calling ---------------------------------------------------------------
function showCallDetail(c) {
  // c is a call record ({peer, thread_id, type, started_at, call_id,
  // request_sent, request_detail}) or a contact row ({name, id, type}).
  const peer = callPeerName(c);
  const threadId = c.thread_id || c.id;
  const type = c.type || "user";
  $("call-peer").textContent = peer;
  $("call-type").textContent = typePill(type);
  $("call-thread").textContent = threadId;
  $("call-timer").textContent =
    fmtElapsed(c.started_at || (currentCall && currentCall.started_at) || Date.now() / 1000);
  detailCall = { peer: { id: threadId }, callId: c.call_id || (currentCall && currentCall.callId) || "",
                 started_at: c.started_at || (currentCall && currentCall.started_at),
                 type: type, requestSent: c.request_sent,
                 requestError: c.request_detail || "" };
  renderCallDetail();
  show("view-call");
}

function renderCallDetail() {
  // Fill the detail view's step-2 diagnostic (§7l, §7m) from the
  // freshest record we have: the /api/calls entry (request_sent /
  // request_detail live there), falling back to what startCall
  // stored on currentCall / what showCallDetail carried over. The
  // 18:09 live test needs this line: it says whether the server
  // accepted the follow-up `request` (11301/12434) carrying the
  // media endpoints — the detail view showed only a generic
  // sentence before, so a rejected step-2 was invisible.
  const cc = currentCall || detailCall;
  const el = $("call-request");
  if (!cc) { el.textContent = ""; return; }
  const id = String(cc.callId || cc.call_id || "");
  const rec = id ? callsData.calls.find((c) => String(c.call_id) === id) : null;
  const sent = rec ? rec.request_sent : cc.requestSent;
  const detail = rec ? (rec.request_detail || "") : (cc.requestError || "");
  if (sent === true) {
    el.textContent = "Bước 2 (11301): đã gửi — server đã nhận đủ lời mời gọi.";
  } else if (sent === false) {
    el.textContent = "Bước 2 (11301): KHÔNG gửi được"
      + (detail ? (" — " + detail) : "")
      + ". Máy bên kia có thể chưa đổ chuông.";
  } else {
    el.textContent = "Bước 2 (11301): chưa có thông tin.";
  }
  // "Bên kia đã nhấc máy" is only useful while the call is still
  // ringing: once it is answered (or ended / gone) the button
  // hides. rec is the freshest /api/calls entry; when it is not
  // there yet (just dialed, first poll pending) the call was just
  // started, so it is ringing by construction.
  const answeredBtn = $("btn-answered");
  if (answeredBtn) {
    const st = rec ? rec.status : "sent";
    answeredBtn.style.display = (st === "sent") ? "" : "none";
  }
  renderCallMedia(rec);
}

async function startCall(peer, kind) {
  if (calling) return; // double tap while a request is in flight.
  calling = true;
  stopCallMedia();
  const callId = Math.floor(Date.now() / 1000);
  const call = { peer, callId, started_at: Date.now() / 1000 };
  try {
  // callId must be a JSON NUMBER in uint32 range (the native engine
  // stores it as %u) — epoch seconds. The old code sent
  // String(Date.now()): a 13-digit string, wrong type AND out of
  // uint32 range, one of the two 114 suspects (§7k). The server
  // normalizes again and returns the effective id, which we adopt
  // so /api/call/end carries the same callId the requestcall used.
  currentCall = call;
  detailCall = call;
  $("call-peer").textContent = callPeerName(peer);
  $("call-type").textContent = typePill(peer.type || "user");
  $("call-thread").textContent = peer.id;
  $("call-state").textContent = "Đang gửi yêu cầu gọi...";
  show("view-call");
  callReqInFlight = true;
  let r;
  try {
    r = await api("/api/call/request", "POST",
      { callee_id: peer.id, call_id: callId,
        type_request: peer.type === "group" ? 5 : 1,
        type: peer.type === "group" ? "group" : (kind === "video" ? "video" : "user"),
        peer_name: isRealName(peer.name, peer.id) ? peer.name : "",
        partners: peer.members || [] });
  } finally {
    callReqInFlight = false;
  }
  if (currentCall !== call) {
    api("/api/call/end", "POST", {
      uid_to: peer.id,
      call_id: (r && r.call_id) || callId,
      type: peer.type === "group" ? "group" : (kind === "video" ? "video" : "user"),
    }).catch(() => {});
    return;
  }
  if (r && r.call_id != null) {
    call.callId = r.call_id;
  }
  // Keep the step-2 outcome (§7l) on the call, so the detail view
  // can show it even before the first /api/calls poll returns it.
  call.requestSent = r && r.request_sent;
  call.requestError = (r && r.request_error) || "";
  // The state line must NOT claim "the other side is ringing"
  // when step 2 (11301) was not sent: the 22:58 live test showed
  // exactly that lie — requestcall (11300) accepted, request
  // (11301) failed on "relays: empty", and the state line still
  // said the far end was ringing. The detail view (renderCallDetail)
  // already shows the step-2 outcome; this line now agrees with it.
  $("call-state").textContent = (r && r.error)
    ? ("Lỗi gọi: " + errText(r.error))
    : (r && r.request_sent === false
      ? ("Đã gửi yêu cầu gọi (bước 1), nhưng bước 2 (11301) KHÔNG gửi được"
         + (r.request_error ? (": " + r.request_error) : "")
         + ". Bên kia có thể chưa đổ chuông.")
      : "Đã gửi yêu cầu gọi. Bên kia đang đổ chuông (tự ngắt sau ~30 giây nếu không trả lời) — tiếng sẽ có khi engine giai đoạn 2 gắn vào.");
  if (r && r.error) currentCall = null;
  await loadCalls();
  renderCallDetail();
  } catch (e) {
    if (currentCall === call) {
      $("call-state").textContent = "Lỗi gọi: " + (e && e.message ? e.message : e);
      currentCall = null;
    }
  } finally {
    calling = false;
  }
}

async function markAnswered() {
  // The peer picked up (seen on their phone, or heard): tell the
  // server the live call is answered (POST /api/call/answered).
  // Until the sync channel parses the peer's answer event, this is
  // the explicit path — the first inbound media (type-04 downlink)
  // is the automatic one. Idempotent: marking twice is harmless.
  const active = callsData.active;
  const cc = currentCall || detailCall;
  const rawId = (cc && (cc.callId || cc.call_id))
    || (active && active.call_id) || "";
  let callId = rawId;
  if (typeof rawId === "string" && /^\d+$/.test(rawId)) {
    callId = parseInt(rawId, 10);
  }
  try {
    await api("/api/call/answered", "POST", { call_id: callId });
  } catch (e) { /* best-effort: the poll below reconciles */ }
  await loadCalls();
  renderCallDetail();
}

async function endCall() {
  if (ending) return; // ignore double taps while an End is in flight.
  // The target is the live call, from wherever it is known:
  // currentCall (started in this page session), detailCall (detail
  // view), or callsData.active (server state — the ONLY source after
  // a page reload, when both locals are null; the old code sent
  // nothing at all then, so the rail's End button was dead, §7m).
  const active = callsData.active;
  const cc = currentCall || detailCall;
  const rawId = (cc && (cc.callId || cc.call_id))
    || (active && active.call_id) || "";
  let callId = rawId;
  if (typeof rawId === "string" && /^\d+$/.test(rawId)) {
    callId = parseInt(rawId, 10); // the real server wants a uint32
    // JSON number, like requestcall (§7k) — a string callId can
    // draw inner 114 from endcall too.
  }
  const uidTo = (cc && cc.peer && cc.peer.id)
    || (active && active.thread_id) || "";
  const callType = (cc && (cc.type || (cc.peer && cc.peer.type)))
    || (active && active.type) || "user";
  ending = true;
  // Optimistic local clear (§7m): the call ends on screen at once.
  // The 18:06 bug also *looked* like "nothing happens" because the
  // UI waited for the whole endcall round-trip before re-rendering.
  // The POST + poll below reconcile with the server afterwards.
  currentCall = null;
  detailCall = null;
  stopCallMedia();
  if (active) {
    active.status = "ended";
    active.ended_at = Date.now() / 1000;
    callsData.active = null;
    const row = callsData.calls.find(
      (c) => String(c.call_id) === String(rawId));
    if (row) { row.status = "ended"; row.ended_at = active.ended_at; }
  }
  renderCalls();
  $("call-state").textContent = "Đã kết thúc cuộc gọi.";
  let endNote = "";
  try {
    const r = await api("/api/call/end", "POST",
      { uid_to: uidTo, call_id: callId, type: callType });
    if (r && r.zalo_endcall_ok === false) {
      endNote = "Đã kết thúc cuộc gọi. "
        + "(Máy chủ Zalo chưa xác nhận kết thúc: "
        + (r.zalo_error || "?") + ")";
    }
  } catch (e) { /* poll below reconciles; the call is ended locally */ }
  ending = false;
  await loadCalls();
  if (endNote) {
    // Stay on the detail view so the warning is visible.
    $("call-state").textContent = endNote;
    show("view-call");
  } else {
    show("view-main");
  }
}

// -- webhooks: settings -------------------------------------------------
// Four families, same names as the addon (set_account_webhook) plus
// the new call family. GET/POST /api/webhooks, POST /api/webhooks/test.
const WEBHOOK_KINDS = ["message", "group_event", "reaction", "call"];
function webhookForm() {
  const cfg = {};
  WEBHOOK_KINDS.forEach((k) => {
    cfg[k + "_webhook_url"] = $(`wh-${k}-url`).value.trim();
    cfg[k + "_enabled"] = $(`wh-${k}-enabled`).checked;
  });
  return cfg;
}
function fillWebhookForm(cfg) {
  WEBHOOK_KINDS.forEach((k) => {
    $(`wh-${k}-url`).value = cfg[k + "_webhook_url"] || "";
    $(`wh-${k}-enabled`).checked = cfg[k + "_enabled"] !== false;
    $(`wh-${k}-result`).textContent = "";
  });
  $("webhooks-error").hidden = true;
  $("webhooks-saved").hidden = true;
  $("wh-save-result").textContent = "";
}
async function loadWebhooks() {
  const cfg = await api("/api/webhooks");
  if (cfg.error) { show("view-login"); stopCallsTimers(); stopInboxTimer(); return; }
  fillWebhookForm(cfg);
  show("view-webhooks");
}
async function saveWebhooks(e) {
  if (e) e.preventDefault();
  $("webhooks-saved").hidden = true;
  const r = await api("/api/webhooks", "POST", webhookForm());
  const err = $("webhooks-error");
  if (r.error) {
    err.hidden = false;
    $("webhooks-error-text").textContent = "Không lưu được: " + errText(r.error);
    return;
  }
  err.hidden = true;
  if (r.config) fillWebhookForm(r.config);
  $("webhooks-saved").hidden = false;
}
async function testWebhook(kind) {
  const out = $(`wh-${kind}-result`);
  const btn = $(`wh-${kind}-test`);
  btn.disabled = true;
  out.className = "test-result";
  out.textContent = "Đang gửi thử…";
  try {
    const r = await api("/api/webhooks/test", "POST", { kind });
    if (r.error) {
      out.className = "test-result bad";
      out.textContent = "Không gửi được: " + errText(r.error);
    } else if (r.dispatched) {
      out.className = "test-result ok";
      out.textContent = "Đã gửi, bên nhận trả HTTP " + r.status + ".";
    } else if (r.reason === "no_url") {
      out.className = "test-result bad";
      out.textContent = "Chưa có địa chỉ cho loại này — dán URL rồi bấm Lưu trước.";
    } else if (r.reason === "disabled") {
      out.className = "test-result bad";
      out.textContent = "Loại này đang tắt — bật công tắc rồi bấm Lưu trước.";
    } else {
      out.className = "test-result bad";
      out.textContent = "Gửi thất bại" + (r.status ? (" (HTTP " + r.status + ")") : "") + ".";
    }
  } catch (e) {
    out.className = "test-result bad";
    out.textContent = "Không gửi được: lỗi mạng.";
  }
  btn.disabled = false;
}
// -- chat theo thread -------------------------------------------------
$("btn-back-chat").onclick = () => { show("view-main"); };
$("btn-chat-call").onclick = () => { if (currentThread) startCall(currentThread); };
$("btn-chat-refresh").onclick = loadThreadHistory;
$("btn-sync-retry").onclick = retrySync;
$("btn-chat-send").onclick = sendChatText;
$("chat-input").onkeydown = (e) => { if (e.key === "Enter" && !e.isComposing && e.keyCode !== 229) sendChatText(); };
$("chat-input").oninput = onChatInput;
$("btn-chat-attach").onclick = () => $("chat-file").click();
$("chat-file").onchange = (e) => {
  // FileList la LIVE: giu tham chieu roi reset value se lam rong
  // chinh list do (regression 30d594b: truoc day chi lay files[0]
  // la File rieng, khong anh huong; tu 30d594b lay ca FileList
  // nen chon file xong khong co gi xay ra voi MOI loai file —
  // live 07/11). Copy sang array TRUOC khi reset value.
  const files = Array.prototype.slice.call(e.target.files || []);
  e.target.value = "";
  if (files.length) sendChatFiles(files);
};
$("btn-chat-record").onclick = toggleRecord;

// -- menu (phones/tablets) -------------------------------------------------
function closeMenu() {
  $("sidebar").classList.remove("open");
  $("btn-menu").setAttribute("aria-expanded", "false");
}

// -- wiring ---------------------------------------------------------------
if ($("btn-qr-web")) $("btn-qr-web").onclick = () => startQr("web");
if ($("btn-qr-pc")) $("btn-qr-pc").onclick = () => startQr("pc");
if ($("btn-qr")) $("btn-qr").onclick = () => startQr(qrClient);
if ($("btn-qr-again")) $("btn-qr-again").onclick = () => startQr(qrClient);
$("btn-logout").onclick = () =>
  api("/api/logout", "POST").then(() => { window.location.href = (window.__zIng || "") + "/login"; })
    .catch(() => { window.location.href = (window.__zIng || "") + "/login"; });
$("btn-end").onclick = endCall;
$("btn-answered").onclick = markAnswered;
$("btn-back").onclick = () => loadMain();
$("btn-retry-contacts").onclick = () => {
  // Guard as well as disabled state: never fire during backoff.
  if (backoffLeft() > 0) return;
  loadMain(true);
};
$("btn-reload-contacts").onclick = () => {
  if (backoffLeft() > 0) return;
  loadMain(true);
};
$("search").oninput = () => { renderList(); renderCalls(); };
$("rail-view-all").onclick = () => { show("view-calls"); };
$("topbar-call").onclick = () => {
  if (callsData.active) showCallDetail(callsData.active);
  else show("view-calls");
};
$("nav-contacts").onclick = () => { show("view-main"); loadMain(); };
$("nav-calls").onclick = async () => { await loadCalls(); show("view-calls"); };
$("nav-webhooks").onclick = loadWebhooks;
$("nav-polls").onclick = openPolls;
$("polls-load").onclick = loadPolls;
$("polls-compute").onclick = computeNonVoters;
$("polls-mode").onchange = () => { $("polls-min").hidden = $("polls-mode").value !== "min"; };
$("polls-all").onchange = () => {
  document.querySelectorAll("#polls-nonvoters input[type=checkbox]").forEach((c) => { c.checked = $("polls-all").checked; });
};
$("polls-remove-selected").onclick = () => removeNonVoters(false);
$("polls-remove-all").onclick = () => removeNonVoters(true);
$("polls-stop").onclick = () => { pollsState.stop = true; $("polls-stop").hidden = true; };
$("webhooks-form").onsubmit = saveWebhooks;
WEBHOOK_KINDS.forEach((k) => {
  $(`wh-${k}-test`).onclick = () => testWebhook(k);
});
$("nav-services").onclick = async () => {
  renderSvcThreadOptions();
  await loadServices();
  show("view-services");
};
$("svc-thread").onchange = () => {
  const sel = $("svc-thread");
  const opt = sel.options[sel.selectedIndex];
  svcThread = { id: sel.value, type: opt.dataset.type || "user",
                name: (opt.textContent || "").split(" · ")[0] };
  $("svc-thread-id").value = "";
  syncSvcThreadBox();
};
$("svc-thread-id").oninput = () => syncSvcThreadBox();
$("svc-search").oninput = svcFilter;
$("svc-thread-type").onchange = () => syncSvcThreadBox();
$("btn-menu").onclick = () => {
  const open = $("sidebar").classList.toggle("open");
  $("btn-menu").setAttribute("aria-expanded", String(open));
};
function setFilter(f) {
  currentFilter = f;
  ["all", "friends", "groups"].forEach((k) => {
    $("filter-" + k).className =
      "count-card" + (k === f ? " on" : "");
  });
  renderList();
}
$("filter-all").onclick = () => setFilter("all");
$("filter-friends").onclick = () => setFilter("friends");
$("filter-groups").onclick = () => setFilter("groups");


// -- Binh chon nhom: ai chua binh chon, xoa khoi nhom (co xac nhan) ---------
// Moi lan xoa, may chu TINH LAI danh sach tu du lieu moi nhat va chi nhan ID nam trong do (khong tin danh sach cua trinh duyet);
// truong/pho nhom va chinh tai khoan nay khong bao gio bi xoa. Xoa toan bo: lap cac dot toi da 10 nguoi, co nut Dung.
let pollsState = { gid: "", name: "", polls: [], result: null, stop: false, busy: false };

function pollsMsg(id, text, isErr) {
  const el = $(id);
  el.textContent = text || "";
  el.hidden = !text;
  if (isErr !== undefined) el.className = isErr ? "error-box" : "note-box";
}
function pollsGroupId() { return $("polls-group").value; }
function pollsSelectedIds() {
  return Array.from(document.querySelectorAll("#polls-list input[type=checkbox]:checked")).map((c) => c.value);
}
function pollsBody(extra) {
  return Object.assign({ poll_ids: pollsSelectedIds(), mode: $("polls-mode").value, min_votes: Number($("polls-min").value) || 1 }, extra || {});
}

async function openPolls() {
  show("view-polls");
  const sel = $("polls-group");
  const prev = sel.value;
  sel.innerHTML = "";
  const groups = (contacts.groups.rows || []);
  groups.forEach((g) => {
    const o = document.createElement("option");
    o.value = g.id;
    o.textContent = displayName({ ...g, type: "group" });
    sel.appendChild(o);
  });
  if (prev) sel.value = prev;
  if (!groups.length) pollsMsg("polls-error", "Chưa có nhóm nào trong danh bạ (bấm «Tải lại» ở Danh bạ).", true);
}

async function loadPolls() {
  const gid = pollsGroupId();
  if (!gid || pollsState.busy) return;
  pollsState = { gid, name: $("polls-group").selectedOptions[0].textContent, polls: [], result: null, stop: false, busy: true };
  pollsMsg("polls-error", ""); pollsMsg("polls-info", "Đang tải bình chọn…", false);
  $("polls-result").hidden = true; $("polls-filter").hidden = true; $("polls-list").innerHTML = "";
  try {
    const r = await api("/api/group/" + encodeURIComponent(gid) + "/polls");
    if (r.error) { pollsMsg("polls-info", ""); pollsMsg("polls-error", r.error, true); return; }
    pollsState.polls = r.polls;
    const g = r.group;
    pollsMsg("polls-info", g.name + ": " + g.members + " thành viên" + (g.complete ? "" : " (danh sách CHƯA ĐỦ: chưa cho xoá)") + ", "
      + r.polls.length + " bình chọn.", false);
    r.polls.forEach((p) => {
      const li = document.createElement("li");
      const cb = document.createElement("input");
      cb.type = "checkbox"; cb.value = p.poll_id; cb.checked = !p.closed && !p.anonymous; cb.disabled = p.anonymous;
      const box = document.createElement("div");
      const title = document.createElement("strong");
      title.textContent = p.question || "(không có câu hỏi)";
      const sub = document.createElement("small");
      sub.textContent = (p.anonymous ? "Ẩn danh: không có danh sách người chọn · " : "") + (p.closed ? "Đã đóng · " : "Đang mở · ")
        + p.voted + " người đã bình chọn · " + p.options.map((o) => o.content + " (" + o.votes + ")").join(" · ");
      box.appendChild(title); box.appendChild(sub);
      li.appendChild(cb); li.appendChild(box);
      $("polls-list").appendChild(li);
    });
    $("polls-filter").hidden = !r.polls.length;
    if (!r.polls.length) pollsMsg("polls-info", g.name + ": nhóm này chưa có bình chọn nào.", false);
  } catch (e) {
    pollsMsg("polls-info", ""); pollsMsg("polls-error", String(e.message || e), true);
  } finally { pollsState.busy = false; }
}

function renderMembers(ul, list, withBox) {
  ul.innerHTML = "";
  list.forEach((m) => {
    const li = document.createElement("li");
    li.dataset.id = m.id;
    if (withBox) {
      const cb = document.createElement("input"); cb.type = "checkbox"; cb.value = m.id; cb.checked = true;
      li.appendChild(cb);
    }
    const box = document.createElement("div");
    const name = document.createElement("strong"); name.textContent = displayName({ ...m, type: "user" });
    const sub = document.createElement("small");
    sub.textContent = m.id + (m.why ? " · " + m.why : "") + " · đã bình chọn " + m.voted + " cuộc";
    box.appendChild(name); box.appendChild(sub);
    li.appendChild(box);
    ul.appendChild(li);
  });
}

async function computeNonVoters() {
  if (pollsState.busy) return;
  if (!pollsSelectedIds().length) { pollsMsg("polls-error", "Chọn ít nhất một bình chọn.", true); return; }
  pollsState.busy = true; pollsMsg("polls-error", ""); pollsMsg("polls-progress", "Đang tính…");
  try {
    const r = await api("/api/group/" + encodeURIComponent(pollsState.gid) + "/poll_non_voters", "POST", pollsBody());
    if (r.error) { pollsMsg("polls-error", r.error, true); $("polls-result").hidden = true; return; }
    pollsState.result = r;
    $("polls-result").hidden = false;
    $("polls-result-title").textContent = r.non_voters.length + " người chưa bình chọn (trên " + r.members_total + " thành viên, " + r.polls_count + " bình chọn)";
    $("polls-skipped").textContent = r.skipped.length ? "Bỏ qua: " + r.skipped.map((s) => s.question + " (" + s.why + ")").join("; ") : "";
    renderMembers($("polls-nonvoters"), r.non_voters, true);
    $("polls-all").checked = true;
    $("polls-protected-title").textContent = "Được giữ lại, không bao giờ bị xoá (" + r.protected.length + ")";
    renderMembers($("polls-protected"), r.protected, false);
    const can = r.members_complete && r.non_voters.length > 0;
    $("polls-remove-selected").disabled = !can; $("polls-remove-all").disabled = !can;
    pollsMsg("polls-progress", r.members_complete ? "" : "Danh sách thành viên của nhóm chưa đủ (nhóm lớn): chỉ xem, chưa cho xoá.");
  } catch (e) { pollsMsg("polls-error", String(e.message || e), true); }
  finally { pollsState.busy = false; }
}

function markGone(ids) {
  ids.forEach((id) => {
    const li = document.querySelector('#polls-nonvoters li[data-id="' + CSS.escape(id) + '"]');
    if (li) { li.classList.add("gone"); const cb = li.querySelector("input"); if (cb) { cb.checked = false; cb.disabled = true; } }
  });
}

async function removeNonVoters(all) {
  if (pollsState.busy || !pollsState.result) return;
  const total = pollsState.result.non_voters.length;
  const picked = Array.from(document.querySelectorAll("#polls-nonvoters input[type=checkbox]:checked")).map((c) => c.value);
  const count = all ? total : picked.length;
  if (!count) { pollsMsg("polls-error", "Chưa chọn ai.", true); return; }
  // Xac nhan: xoa nhieu nguoi thi phai go dung so luong; khong hoan tac duoc.
  const typed = await uiPrompt("Xoá " + count + " người khỏi nhóm «" + pollsState.name + "». Không hoàn tác được.\nGõ đúng số " + count + " để xác nhận:");
  if (typed === null) return;
  if (String(typed).trim() !== String(count)) { pollsMsg("polls-error", "Số xác nhận không khớp: không xoá ai.", true); return; }
  pollsMsg("polls-error", "");
  pollsState.busy = true; pollsState.stop = false; $("polls-stop").hidden = !all;
  let removed = 0, failed = 0, remaining = count;
  try {
    let queue = picked.slice();
    for (let guard = 0; guard < 200 && !pollsState.stop; guard++) {
      const batch = all ? { all: true } : { member_ids: queue.slice(0, 10) };
      if (!all && !batch.member_ids.length) break;
      const r = await api("/api/group/" + encodeURIComponent(pollsState.gid) + "/remove_members", "POST", pollsBody(Object.assign({ confirm: true }, batch)));
      if (r.error) { pollsMsg("polls-error", r.error, true); break; }
      const okIds = r.results.filter((x) => x.ok).map((x) => x.id);
      markGone(okIds);
      removed += okIds.length; failed += r.results.length - okIds.length;
      if (!all) queue = queue.slice(10); else remaining = r.remaining;
      pollsMsg("polls-progress", "Đã xoá " + removed + " người" + (failed ? ", lỗi " + failed : "") + (all ? ", còn " + remaining : "") + "…");
      if (all ? (r.remaining === 0 || !okIds.length) : !queue.length) break;
      await new Promise((res) => setTimeout(res, 1500));
    }
    pollsMsg("polls-progress", (pollsState.stop ? "Đã dừng. " : "Xong. ") + "Đã xoá " + removed + " người" + (failed ? ", " + failed + " lỗi (kiểm tra quyền trưởng/phó nhóm)" : "") + ".");
  } catch (e) { pollsMsg("polls-error", String(e.message || e), true); }
  finally { pollsState.busy = false; $("polls-stop").hidden = true; }
}

// -- tieng / hinh trong cuoc goi + cai dat thiet bi ------------------------
let mediaBusy = false;

function liveCallId() {
  const cc = currentCall || detailCall;
  const id = cc ? String(cc.callId || cc.call_id || "") : "";
  if (id) return id;
  return callsData.active ? String(callsData.active.call_id) : "";
}

function renderCallMedia(rec) {
  const box = $("call-media");
  if (!box) return;
  const vupBox = $("call-vup-box");
  const answered = rec && rec.status === "answered";
  box.hidden = !answered;
  if (!answered) {
    if (vupBox) { vupBox.hidden = true; vupBox.replaceChildren(); }
    return;
  }
  loadHaDevices(false);
  const m = rec.media || {};
  const mic = m.mic, vid = m.video, spk = m.speaker;
  const parts = [];
  const n0 = (v) => (v == null ? 0 : v);
  parts.push("Mic: " + (mic ? (mic.alive ? "đang phát (" + n0(mic.frames) + " khung)" : "đã dừng") : "tắt"));
  parts.push("Hình: " + (vid ? (vid.alive ? "đang phát (" + n0(vid.frames) + " khung, " + n0(vid.keys) + " khung khoá)" : "đã dừng") : "tắt"));
  parts.push("Loa trực tiếp: " + (spk ? (spk.alive ? "đang phát (" + n0(spk.frames) + " khung" + (spk.echo_guard ? ", chống vọng: đã chặn mic " + n0(spk.mic_suppressed) + " lần" : "") + ")" : "đã dừng") : "tắt"));
  if (m.srtp) parts.push("SRTP: " + m.srtp);
  $("call-media-state").textContent = parts.join(" · ");
  const audio = $("call-audio");
  if (m.audio_token && audio) audio.dataset.src = "/api/call/audio/out/" + m.audio_token;
  const vu = rec.diag && rec.diag.video_upgrade;
  const noUpgrade = rec.type === "video" || rec.type === "group";
  $("btn-upgrade-video").hidden = noUpgrade;
  $("btn-upgrade-video").disabled = !!(vu && vu.status === "pending");
  if (vupBox) {
    vupBox.replaceChildren();
    if (!vu || noUpgrade) {
      vupBox.hidden = true;
    } else if (vu.direction === "in" && vu.status === "pending") {
      vupBox.hidden = false;
      const toSec = (v) => { const n = Number(v) || 0; return n > 1e12 ? n / 1000 : n; };
      const req = toSec(vu.requested_at || vu.at);
      const exp = toSec(vu.expires_at) || (req ? req + (Number(vu.timeout_s) || 30) : 0);
      const rem = exp ? Math.max(0, Math.ceil(exp - Date.now() / 1000)) : 30;
      const msg = document.createElement("span");
      msg.textContent = callPeerName(rec) + " muốn bật video (" + rem + "s)";
      const ok = document.createElement("button");
      ok.type = "button";
      ok.className = "btn btn-primary";
      ok.textContent = "Đồng ý";
      ok.onclick = () => mediaCall("/api/call/upgrade_video", { action: "accept" }, "Đã chuyển sang cuộc gọi video.");
      const no = document.createElement("button");
      no.type = "button";
      no.className = "btn btn-secondary";
      no.textContent = "Từ chối";
      no.onclick = () => mediaCall("/api/call/upgrade_video", { action: "reject" }, "Đã từ chối bật video.");
      vupBox.append(msg, ok, no);
    } else if (vu.direction === "out" && vu.status === "pending") {
      vupBox.hidden = false;
      const msg = document.createElement("span");
      msg.textContent = "Đang chờ bên kia đồng ý bật video…";
      vupBox.append(msg);
    } else if (vu.direction === "out" && vu.status === "rejected") {
      vupBox.hidden = false;
      const msg = document.createElement("span");
      msg.textContent = "Bên kia đã từ chối bật video.";
      vupBox.append(msg);
    } else if (vu.direction === "out" && vu.status === "timeout") {
      vupBox.hidden = false;
      const msg = document.createElement("span");
      msg.textContent = "Bên kia không phản hồi yêu cầu bật video.";
      vupBox.append(msg);
    } else {
      vupBox.hidden = true;
    }
  }
}

async function mediaCall(path, body, okNote) {
  if (mediaBusy) return;
  mediaBusy = true;
  try {
    const r = await api(callAccountPath(path), "POST", Object.assign({ call_id: liveCallId() }, body));
    $("call-media-state").textContent = r.ok === false
      ? ("Lỗi: " + (r.error || "không rõ"))
      : (okNote || "Đã gửi lệnh.");
    await loadCalls();
  } catch (e) {
    $("call-media-state").textContent = "Lỗi: " + (e.message || e);
  } finally { mediaBusy = false; }
}

// «Thêm thiết bị»: danh sách thiết bị trong HA (HA đẩy xuống app; giao diện chỉ thấy id + tên). Chọn xong thì nối thẳng vào cuộc gọi đang nói.
let haDevicesLoaded = false;
async function loadHaDevices(force) {
  if (haDevicesLoaded && !force) return;
  try {
    const r = await api("/api/settings/ha_devices");
    const d = (r && r.devices) || {};
    for (const kind of ["mic", "speaker", "camera"]) {
      const sel = $("sel-dev-" + kind);
      if (!sel) continue;
      const label = { mic: "Mic", speaker: "Loa", camera: "Camera" }[kind];
      sel.innerHTML = "";
      const none = document.createElement("option");
      none.value = ""; none.textContent = label + ": không chọn";
      sel.appendChild(none);
      for (const it of (d[kind] || [])) {
        const o = document.createElement("option");
        o.value = it.id; o.textContent = label + ": " + it.name;
        sel.appendChild(o);
      }
    }
    haDevicesLoaded = true;
    const total = ["mic", "speaker", "camera"].reduce((n, k) => n + ((d[k] || []).length), 0);
    $("add-device-hint").textContent = total
      ? "Danh sách lấy từ Home Assistant (thêm thiết bị ở HA, không phải ở đây). Muốn nhập tay địa chỉ thì dùng mục «Thiết bị»."
      : "Home Assistant chưa đẩy danh sách thiết bị xuống. Mở HA (tích hợp Ralo Call) hoặc nhập tay địa chỉ ở mục «Thiết bị».";
  } catch (e) { /* chưa đăng nhập / mạng lỗi: giữ danh sách cũ */ }
}

$("btn-dev-apply").onclick = async () => {
  const picks = [["mic", "mic"], ["speaker", "speaker"], ["camera", "video"]]
    .map(([kind, target]) => [target, $("sel-dev-" + kind).value]).filter(([, v]) => v);
  if (!picks.length) { $("call-media-state").textContent = "Chưa chọn thiết bị nào."; return; }
  for (const [target, id] of picks) {
    await mediaCall("/api/call/media", { target, ha_device: id }, "Đã nối " + id + ".");
  }
};
$("btn-upgrade-video").onclick = () => mediaCall("/api/call/upgrade_video", { action: "request" }, "Đang chờ bên kia đồng ý bật video…");
$("btn-video-default").onclick = () => mediaCall("/api/call/media", { target: "video" }, "Đang phát camera mặc định…");
$("btn-video-test").onclick = () => mediaCall("/api/call/video", { source: "test" }, "Đang phát hình thử…");
$("btn-video-stop").onclick = () => mediaCall("/api/call/media", { action: "stop", target: "video" }, "Đã tắt hình.");
$("btn-mic-default").onclick = () => mediaCall("/api/call/media", { target: "mic" }, "Đang phát mic mặc định…");
$("btn-mic-test").onclick = () => mediaCall("/api/call/media", { target: "mic", source: "test" }, "Đang phát âm 440 Hz…");
$("btn-speaker-default").onclick = () => mediaCall("/api/call/media", { target: "speaker" }, "Đang bật loa trực tiếp…");
$("btn-speaker-stop").onclick = () => mediaCall("/api/call/media", { action: "stop", target: "speaker" }, "Đã tắt loa trực tiếp.");
$("btn-mic-stop").onclick = () => { stopBrowserMic(); mediaCall("/api/call/media", { action: "stop", target: "mic" }, "Đã tắt mic."); };
$("btn-listen").onclick = () => {
  const a = $("call-audio");
  if (!a.dataset.src) { $("call-media-state").textContent = "Chưa có luồng tiếng (cuộc gọi chưa nối media)."; return; }
  a.src = a.dataset.src;
  a.play().catch((e) => { $("call-media-state").textContent = "Trình duyệt chặn tự phát âm thanh — bấm Nghe lại hoặc cho phép âm thanh (" + ((e && e.message) || e) + ")."; });
};

// Mic trinh duyet: getUserMedia -> PCM16 16 kHz -> POST moi 100 ms.
let browserMic = null;
let browserMicStarting = false;
async function startBrowserMic() {
  if (browserMicStarting) return;
  const id = liveCallId();
  if (!id) return;
  if (window.isSecureContext === false || !navigator.mediaDevices || !navigator.mediaDevices.getUserMedia) {
    $("call-media-state").textContent = window.isSecureContext === false
      ? "Trình duyệt chặn micro trên HTTP thường — chỉ cho phép qua HTTPS (Home Assistant Ingress / reverse proxy) hoặc localhost."
      : "Trình duyệt không cho dùng mic (cần HTTPS hoặc localhost).";
    return;
  }
  stopBrowserMic();
  browserMicStarting = true;
  let stream = null;
  let ctx = null;
  try {
    stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true } });
    ctx = new AudioContext();
    if (ctx.state === "suspended") await ctx.resume().catch(() => {});
    if (liveCallId() !== id) {
      stream.getTracks().forEach((t) => t.stop());
      ctx.close().catch(() => {});
      return;
    }
    const src = ctx.createMediaStreamSource(stream);
    const proc = ctx.createScriptProcessor(4096, 1, 1);
    let pending = new Int16Array(0);
    let micErrs = 0, micLastWarn = 0, lastErrKey = "";
    let inFlight = 0;
    const reportMicErr = (key, msg, fatal) => {
      const now = Date.now();
      if (fatal || key !== lastErrKey || now - micLastWarn > 4000) {
        $("call-media-state").textContent = msg;
        micLastWarn = now; lastErrKey = key;
      }
      if (fatal || micErrs >= 5) stopBrowserMic();
    };
    proc.onaudioprocess = (ev) => {
      const input = ev.inputBuffer.getChannelData(0);
      const ratio = ctx.sampleRate / 16000;
      const n = Math.floor(input.length / ratio);
      const out = new Int16Array(n);
      for (let i = 0; i < n; i++) {
        const s = Math.max(-1, Math.min(1, input[Math.floor(i * ratio)]));
        out[i] = s < 0 ? s * 0x8000 : s * 0x7fff;
      }
      const merged = new Int16Array(pending.length + out.length);
      merged.set(pending); merged.set(out, pending.length);
      let off = 0;
      while (merged.length - off >= 1600) {          // 100 ms = 1600 mau
        const chunk = merged.slice(off, off + 1600);
        off += 1600;
        if (inFlight >= 2) continue;
        inFlight++;
        fetch("/api/call/audio/in/" + encodeURIComponent(id), { method: "POST", body: chunk.buffer })
          .then(async (r) => {
            if (!browserMic) return;
            if (r.ok) { micErrs = 0; lastErrKey = ""; return; }
            micErrs++;
            const d = await r.json().catch(() => ({}));
            const code = d.error || ("HTTP " + r.status);
            const fatal = r.status === 401 || r.status === 404;
            reportMicErr("http:" + r.status + ":" + code, fatal ? "Mic đã dừng (" + code + ")." : "Lỗi gửi tiếng mic (" + code + ")", fatal);
          })
          .catch((e) => {
            if (!browserMic) return;
            micErrs++;
            reportMicErr("net", "Mất kết nối gửi tiếng mic: " + ((e && e.message) || "lỗi mạng"), false);
          })
          .finally(() => { inFlight = Math.max(0, inFlight - 1); });
      }
      pending = merged.slice(off);
    };
    src.connect(proc); proc.connect(ctx.destination);
    browserMic = { stream, ctx, proc, src };
    $("call-media-state").textContent = "Đang phát mic trình duyệt…";
  } catch (e) {
    if (stream) stream.getTracks().forEach((t) => t.stop());
    if (ctx && ctx.close) ctx.close().catch(() => {});
    $("call-media-state").textContent = "Không mở được mic: " + (e && e.message ? e.message : e);
  } finally {
    browserMicStarting = false;
  }
}
function stopBrowserMic() {
  if (!browserMic) return;
  try { browserMic.proc.disconnect(); browserMic.src.disconnect(); } catch (e) { /* da dong */ }
  browserMic.stream.getTracks().forEach((t) => t.stop());
  browserMic.ctx.close().catch(() => {});
  browserMic = null;
}
function stopCallMedia() {
  stopBrowserMic();
  const a = $("call-audio");
  if (a) {
    try { if (typeof a.pause === "function") a.pause(); } catch (e) {}
    if (typeof a.removeAttribute === "function") a.removeAttribute("src");
    else a.src = "";
    if (a.dataset) delete a.dataset.src;
    try { if (typeof a.load === "function") a.load(); } catch (e) {}
  }
}
$("btn-mic-browser").onclick = startBrowserMic;

// Cai dat thiet bi mac dinh
async function loadDevices() {
  try {
    const r = await api("/api/settings/devices");
    const d = r.devices || {};
    $("dev-mic-url").value = d.mic_url || "";
    $("dev-mic-format").value = d.mic_format || "auto";
    $("dev-auto-mic").checked = !!d.auto_mic;
    $("dev-speaker-url").value = d.speaker_url || "";
    $("dev-echo-guard").checked = !!d.echo_guard;
    $("dev-camera-url").value = d.camera_url || "";
    const v = d.video || {};
    $("dev-width").value = v.width || 1280;
    $("dev-height").value = v.height || 720;
    $("dev-fps").value = v.fps || 24;
    $("dev-bitrate").value = v.bitrate_kbps || 900;
    $("dev-auto-video").checked = !!d.auto_video_on_request;
    $("dev-auto-delay").value = d.auto_video_delay || 0;
    $("devices-note").textContent = "";
  } catch (e) {
    $("devices-note").textContent = "Không tải được cài đặt: " + (e.message || e);
  }
}
async function saveDevices(ev) {
  ev.preventDefault();
  try {
    const r = await api("/api/settings/devices", "POST", {
      mic_url: $("dev-mic-url").value.trim(),
      mic_format: $("dev-mic-format").value,
      auto_mic: $("dev-auto-mic").checked,
      speaker_url: $("dev-speaker-url").value.trim(),
      echo_guard: $("dev-echo-guard").checked,
      camera_url: $("dev-camera-url").value.trim(),
      auto_video_on_request: $("dev-auto-video").checked,
      auto_video_delay: +$("dev-auto-delay").value || 0,
      video: { width: +$("dev-width").value, height: +$("dev-height").value,
               fps: +$("dev-fps").value, bitrate_kbps: +$("dev-bitrate").value },
    });
    $("devices-note").textContent = r.ok ? "Đã lưu." : ("Không lưu được: " + (errText(r.error) || ""));
    if (r.ok) await loadDevices();
  } catch (e) {
    $("devices-note").textContent = "Không lưu được: " + (e.message || e);
  }
}
$("devices-form").onsubmit = saveDevices;
$("nav-devices").onclick = async () => { show("view-devices"); await loadDevices(); };

// Doi mat khau app
const PW_ERRORS = {
  sai_mat_khau_cu: "Mật khẩu hiện tại không đúng.",
  mat_khau_qua_ngan: "Mật khẩu mới phải từ 8 ký tự.",
  mat_khau_qua_dai: "Mật khẩu mới quá dài (tối đa 256 ký tự).",
  mat_khau_trung: "Mật khẩu mới phải khác mật khẩu cũ.",
  managed_by_env: "Mật khẩu đang đặt bằng biến môi trường ZALO_PC_APP_PASSWORD_HASH của container: đổi ở cấu hình container, không đổi được ở đây.",
  qua_nhieu_lan_sai: "Sai quá nhiều lần, thử lại sau 15 phút.",
};
async function openAccount() {
  show("view-account");
  $("account-note").textContent = "";
  try {
    const st = await (await fetch("/api/app/status")).json();
    const can = st.can_change_password !== false;
    $("account-save").disabled = !can;
    if (!can) $("account-note").textContent = PW_ERRORS.managed_by_env;
  } catch (e) { /* giu form, loi se hien khi gui */ }
}
async function saveAccount(ev) {
  ev.preventDefault();
  const note = $("account-note");
  if ($("acc-new").value !== $("acc-new2").value) {
    note.textContent = "Hai ô mật khẩu mới không giống nhau.";
    return;
  }
  const r = await fetch("/api/app/password", {
    method: "POST", headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ old_password: $("acc-old").value, new_password: $("acc-new").value }),
  });
  let d = {};
  try { d = await r.json(); } catch (e) { /* khong phai JSON */ }
  if (r.ok && d.ok) {
    note.textContent = "Đã đổi mật khẩu" + (d.other_sessions_revoked ? " (đã đăng xuất " + d.other_sessions_revoked + " phiên khác)." : ".");
    $("account-form").reset();
  } else {
    note.textContent = PW_ERRORS[d.error] || ("Không đổi được mật khẩu (" + (errText(d.error) || r.status) + ").");
  }
}
$("account-form").onsubmit = saveAccount;
$("nav-account").onclick = openAccount;

// Khởi động: hiện màn hình chờ trung tính TRƯỚC khi biết phiên,
// rồi loadMain() mới quyết định view theo /api/status — trang QR
// chỉ hiện khi status chứng minh là chưa đăng nhập, không bao giờ
// là view mặc định lúc tải trang (lỗi nháy QR 2026-11-05).
show("view-loading");
loadMain();
