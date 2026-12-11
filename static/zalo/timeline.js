/* Ralo — Tường nhà (Nhật ký điện thoại). Không cần bước build.
   Chữ từ người dùng/API luôn đi qua textContent / h(), tuyệt đối không innerHTML.
   Mọi ảnh ngoài đi qua proxy /api/timeline/image?url=... với referrerPolicy="no-referrer". */
(() => {
"use strict";

var WARNING_TEXT = "Đăng nhập kiểu điện thoại có thể đăng xuất Zalo trên điện thoại đang dùng tài khoản này; có rủi ro bị Zalo khoá";
var RISK_ACK_LABEL = "Tôi hiểu rủi ro và muốn tiếp tục (khuyên dùng tài khoản thử)";

var ctx = {
  api: null,
  apiForm: null,
  withAcct: function (u) { return u; },
  h: null,
  uiConfirm: null,
  toast: function () {},
  S: { uid: "" },
  onMobileStatus: null,
};

function defaultH(tag, props) {
  var el = document.createElement(tag);
  if (props) {
    for (var k in props) {
      if (!Object.prototype.hasOwnProperty.call(props, k)) continue;
      var v = props[k];
      if (v == null || v === false) continue;
      if (k === "class") el.className = v;
      else if (k === "style" && typeof v === "object") Object.assign(el.style, v);
      else if (k.slice(0, 2) === "on" && typeof v === "function") el.addEventListener(k.slice(2).toLowerCase(), v);
      else if (v === true) el.setAttribute(k, "");
      else if (k === "value" || k === "checked" || k === "disabled" || k === "hidden") el[k] = v;
      else el.setAttribute(k, String(v));
    }
  }
  for (var i = 2; i < arguments.length; i++) {
    var kid = arguments[i];
    if (Array.isArray(kid)) {
      for (var j = 0; j < kid.length; j++) {
        if (kid[j] != null && kid[j] !== false) el.append(kid[j]);
      }
    } else if (kid != null && kid !== false) {
      el.append(kid);
    }
  }
  return el;
}

function h() {
  var fn = typeof ctx.h === "function" ? ctx.h : defaultH;
  return fn.apply(null, arguments);
}

function withAcct(url) {
  if (typeof ctx.withAcct === "function") return ctx.withAcct(url);
  return url;
}

function showToast(msg, ms) {
  if (typeof ctx.toast === "function") ctx.toast(msg, ms);
}

function confirmAction(msg) {
  if (typeof ctx.uiConfirm === "function") return ctx.uiConfirm(msg);
  return Promise.resolve(false);
}

function currentUid() {
  return String((ctx.S && ctx.S.uid) || "");
}

function makeInitialState() {
  return {
    status: null,
    statusLoaded: false,
    statusLoading: false,
    statusErr: "",
    riskAck: false,
    loginStep: "password", // "password" | "otp" | "secure_verification"
    loginBusy: false,
    loginErr: "",
    phone: "",
    password: "",
    otpCode: "",
    otpInfo: null,
    secureUrl: "",
    seqLoading: false,
    seqLoaded: false,
    seqChoices: [],
    seqSelected: [],
    seqStatus: "",
    seqErr: "",
    seqEnabledQr: true,
    seqBusy: false,
    secureOtpBusy: false,
    secureOtpErr: "",
    qrLoading: false,
    qrImage: "",
    qrRemainSecs: 0,
    qrStatus: "",
    qrFriendName: "",
    qrErr: "",
    qrCompletedOnce: false,
    posts: [],
    nextCursor: null,
    feedLoaded: false,
    feedLoading: false,
    feedLoadingMore: false,
    feedErr: "",
    notifications: [],
    notifLoaded: false,
    composeText: "",
    composePrivacy: "only_me",
    selectedFile: null,
    composeBusy: false,
    composeErr: "",
    activePost: null,
    activePostLoading: false,
    activePostErr: "",
    comments: [],
    commentsCursor: null,
    commentsHasMore: false,
    commentsLoading: false,
    commentsErr: "",
    commentInput: "",
    commentBusy: false,
    likers: [],
    likersLoading: false,
    likersErr: "",
  };
}

var state = makeInitialState();
var stateGen = 0;
var feedSeq = 0;
var modalGen = 0;
var qrPollTimer = null;
var qrCountdownTimer = null;
var qrPollInFlight = false;
var qrPollGen = 0;
var visibilityBound = false;

function safeExternalHttpsUrl(raw) {
  var s = String(raw || "").trim();
  if (!s) return "";
  try {
    var u = new URL(s);
    return u.protocol === "https:" ? u.href : "";
  } catch (e) {
    return "";
  }
}

function safeQrImageUrl(raw) {
  var s = String(raw || "").trim();
  if (!s) return "";
  var https = safeExternalHttpsUrl(s);
  if (https) return https;
  if (/^data:image\/(png|jpeg|jpg|webp|gif);base64,[A-Za-z0-9+/=]+$/i.test(s)) {
    return s;
  }
  return "";
}

function stopSecurePolling() {
  if (qrPollTimer !== null) {
    clearInterval(qrPollTimer);
    qrPollTimer = null;
  }
  if (qrCountdownTimer !== null) {
    clearInterval(qrCountdownTimer);
    qrCountdownTimer = null;
  }
  qrPollGen++;
  qrPollInFlight = false;
  if (state && state.qrLoading) {
    state.qrLoading = false;
  }
}

function resetSecureVerificationState() {
  state.seqLoading = false;
  state.seqLoaded = false;
  state.seqChoices = [];
  state.seqSelected = [];
  state.seqStatus = "";
  state.seqErr = "";
  state.seqEnabledQr = true;
  state.seqBusy = false;
  state.secureOtpBusy = false;
  state.secureOtpErr = "";
  state.qrLoading = false;
  state.qrImage = "";
  state.qrRemainSecs = 0;
  state.qrStatus = "";
  state.qrFriendName = "";
  state.qrErr = "";
  state.qrCompletedOnce = false;
}

function onVisibilityChange() {
  if (typeof document === "undefined") return;
  if (document.hidden === true) {
    stopSecurePolling();
    return;
  }
  var onTimelineTab = !ctx.S || !ctx.S.tab || ctx.S.tab === "timeline";
  if (document.hidden === false
    && onTimelineTab
    && (!state.status || !state.status.logged_in)
    && state.loginStep === "secure_verification") {
    if (state.qrStatus === "waiting" && safeQrImageUrl(state.qrImage) && state.qrRemainSecs > 0) {
      startSecureQrPolling();
    } else if (state.qrStatus === "" && !state.qrLoading && !state.qrImage && safeExternalHttpsUrl(state.secureUrl)) {
      loadSecureQr(false);
    }
  }
}

function timelineImgUrl(raw) {
  var s = String(raw || "").trim();
  if (!s) return "";
  if (s.startsWith("/api/timeline/image?")) return withAcct(s);
  try {
    var u = new URL(s);
    if (u.protocol === "https:" || u.protocol === "http:") {
      return withAcct("/api/timeline/image?url=" + encodeURIComponent(u.href));
    }
  } catch (e) { /* URL không hợp lệ */ }
  return "";
}

function argbToCss(val) {
  if (val == null || val === "") return "";
  if (typeof val === "string") {
    var s = val.trim();
    if (!s) return "";
    if (/^#([0-9a-f]{3}|[0-9a-f]{6})$/i.test(s)) return s;
    if (/^#[0-9a-f]{8}$/i.test(s)) {
      var hexNum = parseInt(s.slice(1), 16);
      if (Number.isFinite(hexNum)) val = hexNum;
    }
  }
  var n = Number(val);
  if (!Number.isFinite(n) || n === -1 || n === 0) return "";
  var u = n >>> 0;
  var a = (u >>> 24) & 255;
  if (a === 0 && u > 0) a = 255;
  var r = (u >>> 16) & 255;
  var g = (u >>> 8) & 255;
  var b = u & 255;
  var alpha = Math.round((a / 255) * 1000) / 1000;
  return "rgba(" + r + ", " + g + ", " + b + ", " + alpha + ")";
}

function pad2(n) {
  return n < 10 ? "0" + n : String(n);
}

function formatTime(raw) {
  var n = Number(raw);
  if (!Number.isFinite(n) || n <= 0) return "";
  var ms = n > 1e12 ? n : n * 1000;
  var d = new Date(ms);
  if (isNaN(d.getTime())) return "";
  return pad2(d.getDate()) + "/" + pad2(d.getMonth() + 1) + "/" + d.getFullYear() + " " + pad2(d.getHours()) + ":" + pad2(d.getMinutes());
}

function initialsOf(name) {
  var parts = String(name || "").trim().split(/\s+/).filter(Boolean);
  if (!parts.length) return "?";
  if (parts.length === 1) return parts[0].slice(0, 1).toUpperCase();
  return (parts[0].slice(0, 1) + parts[parts.length - 1].slice(0, 1)).toUpperCase();
}

function hueOf(id) {
  var s = String(id || "");
  var x = 0;
  for (var i = 0; i < s.length; i++) x = (x * 31 + s.charCodeAt(i)) % 360;
  return x;
}

function makeAvatar(url, name, uid, cls) {
  var el = h("span", { class: "av " + (cls || "sm"), style: "--h:" + hueOf(uid) });
  var fb = function () { el.textContent = initialsOf(name); };
  var proxied = timelineImgUrl(url);
  if (proxied) {
    var img = h("img", { src: proxied, alt: "", loading: "lazy", referrerpolicy: "no-referrer" });
    img.addEventListener("error", function () { img.remove(); fb(); });
    el.append(img);
  } else {
    fb();
  }
  return el;
}

function postIdOf(post) {
  if (!post) return "";
  var id = post.fid != null ? post.fid : (post.id != null ? post.id : post.feed_id);
  return id != null ? String(id) : "";
}

function postAuthorUid(post) {
  if (!post) return "";
  var v = post.author_uid != null ? post.author_uid
    : (post.authorUid != null ? post.authorUid
    : (post.author && (post.author.uid != null ? post.author.uid : post.author.id)));
  return v != null ? String(v) : "";
}

function postAuthorName(post) {
  if (!post) return "Người dùng Zalo";
  return String(
    post.author_name || post.authorName
    || (post.author && (post.author.display_name || post.author.name))
    || "Người dùng Zalo"
  );
}

function postAuthorAvatar(post) {
  if (!post) return "";
  return String(
    post.author_avatar_url || post.authorAvatarUrl || post.author_avatar || post.authorAvatar
    || (post.author && (post.author.avatar_url || post.author.avatar))
    || ""
  );
}

function postPrivacyLabel(post) {
  if (!post) return "";
  var p = post.privacy;
  if (p === "only_me" || p === 1 || p === "1") return "Chỉ mình tôi";
  if (p === "friends" || p === 0 || p === "0") return "Bạn bè";
  return "";
}

function postPhotosOf(post) {
  if (!post) return [];
  var raw = Array.isArray(post.photos) ? post.photos
    : (Array.isArray(post.media) ? post.media
    : (Array.isArray(post.images) ? post.images : []));
  var out = [];
  for (var i = 0; i < raw.length; i++) {
    var item = raw[i];
    var src = typeof item === "string" ? item
      : (item && (item.origin || item.url || item.thumb || item.thumb_url || item.thumbUrl || item.src));
    var proxied = timelineImgUrl(src);
    if (proxied) out.push(proxied);
  }
  return out;
}

function postFtype(post) {
  if (!post) return 0;
  var t = post.ftype != null ? post.ftype : post.type;
  return Number(t) || 0;
}

function updateSubHeader() {
  var sub = document.getElementById("timeline-sub");
  if (!sub) return;
  if (state.statusLoading && !state.statusLoaded) {
    sub.textContent = "Đang tải…";
    return;
  }
  if (!state.status || !state.status.logged_in) {
    sub.textContent = "Chưa đăng nhập kiểu điện thoại";
    return;
  }
  var name = state.status.display_name || "Tài khoản điện thoại";
  var conn = state.status.connected ? "Đã kết nối" : "Chờ kết nối";
  sub.textContent = name + " · " + conn;
}

async function fetchStatus(force) {
  if (typeof ctx.api !== "function") return;
  var reqUid = currentUid();
  var gen = stateGen;
  state.statusLoading = true;
  state.statusErr = "";
  updateSubHeader();
  draw();
  try {
    var res = await ctx.api("/api/mobile/status" + (force ? "?force=1" : ""));
    if (gen !== stateGen || currentUid() !== reqUid) return;
    state.statusLoading = false;
    state.statusLoaded = true;
    if (!res || res.error) {
      state.statusErr = (res && res.error) ? String(res.error) : "Không kiểm tra được trạng thái điện thoại";
      draw();
      return;
    }
    state.status = res;
    if (typeof ctx.onMobileStatus === "function") ctx.onMobileStatus(res);
    if (res.logged_in) {
      stopSecurePolling();
      resetSecureVerificationState();
      state.loginStep = "password";
      state.loginErr = "";
      state.otpInfo = null;
      state.secureUrl = "";
      if (!state.feedLoaded || force) {
        loadNotifications();
        loadFeed(false);
      }
    } else if (res.pending_otp && state.loginStep === "password") {
      state.loginStep = "otp";
    }
  } catch (e) {
    if (gen !== stateGen || currentUid() !== reqUid) return;
    state.statusLoading = false;
    state.statusErr = (e && e.message) ? String(e.message) : "Lỗi kết nối máy chủ";
  }
  updateSubHeader();
  draw();
}

async function loadNotifications() {
  if (typeof ctx.api !== "function") return;
  var reqUid = currentUid();
  var gen = stateGen;
  try {
    var res = await ctx.api("/api/timeline/notifications");
    if (gen !== stateGen || currentUid() !== reqUid) return;
    if (res && !res.error) {
      var items = Array.isArray(res.notifications) ? res.notifications
        : (Array.isArray(res.items) ? res.items : (Array.isArray(res) ? res : []));
      state.notifications = items.slice(0, 50);
      state.notifLoaded = true;
      drawNotificationStrip();
    }
  } catch (e) { /* bỏ qua lỗi tải thông báo nền */ }
}

function feedUrlWithCursor(cursor) {
  if (!cursor) return "/api/timeline/feed";
  if (typeof cursor === "string") return "/api/timeline/feed?cursor=" + encodeURIComponent(cursor);
  if (typeof cursor === "object") {
    var parts = [];
    if (cursor.cursor != null) parts.push("cursor=" + encodeURIComponent(String(cursor.cursor)));
    else parts.push("cursor=" + encodeURIComponent(JSON.stringify(cursor)));
    if (cursor.page != null) parts.push("page=" + encodeURIComponent(String(cursor.page)));
    if (cursor.last_feed_id != null) parts.push("last_feed_id=" + encodeURIComponent(String(cursor.last_feed_id)));
    if (cursor.lastFeedId != null) parts.push("last_feed_id=" + encodeURIComponent(String(cursor.lastFeedId)));
    if (cursor.max_feed_id != null) parts.push("max_feed_id=" + encodeURIComponent(String(cursor.max_feed_id)));
    if (cursor.maxFeedId != null) parts.push("max_feed_id=" + encodeURIComponent(String(cursor.maxFeedId)));
    if (cursor.feed_version != null) parts.push("feed_version=" + encodeURIComponent(String(cursor.feed_version)));
    if (cursor.feedVersion != null) parts.push("feed_version=" + encodeURIComponent(String(cursor.feedVersion)));
    return "/api/timeline/feed?" + parts.join("&");
  }
  return "/api/timeline/feed";
}

async function loadFeed(append) {
  if (typeof ctx.api !== "function") return;
  var reqUid = currentUid();
  var gen = stateGen;
  var seq;
  if (append) {
    if (!state.nextCursor || state.feedLoadingMore) return;
    seq = feedSeq;
    state.feedLoadingMore = true;
  } else {
    seq = ++feedSeq;
    state.feedLoading = true;
    state.feedErr = "";
  }
  draw();
  try {
    var url = append ? feedUrlWithCursor(state.nextCursor) : "/api/timeline/feed";
    var res = await ctx.api(url);
    if (gen !== stateGen || currentUid() !== reqUid || seq !== feedSeq) return;
    state.feedLoading = false;
    state.feedLoadingMore = false;
    state.feedLoaded = true;
    if (!res || res.error) {
      state.feedErr = (res && res.error) ? String(res.error) : "Không tải được Tường nhà";
      draw();
      return;
    }
    var incoming = Array.isArray(res.posts) ? res.posts : (Array.isArray(res.items) ? res.items : []);
    if (append) {
      var seen = new Set(state.posts.map(postIdOf));
      for (var i = 0; i < incoming.length; i++) {
        var fid = postIdOf(incoming[i]);
        if (!fid || !seen.has(fid)) {
          if (fid) seen.add(fid);
          state.posts.push(incoming[i]);
        }
      }
    } else {
      state.posts = incoming.slice();
    }
    state.nextCursor = res.next_cursor != null ? res.next_cursor : (res.nextCursor != null ? res.nextCursor : null);
    state.feedErr = "";
  } catch (e) {
    if (gen !== stateGen || currentUid() !== reqUid || seq !== feedSeq) return;
    state.feedLoading = false;
    state.feedLoadingMore = false;
    state.feedErr = (e && e.message) ? String(e.message) : "Lỗi tải Tường nhà";
  }
  draw();
}

async function submitLogin() {
  if (!state.riskAck || state.loginBusy) return;
  var phone = String(state.phone || "").trim();
  var password = String(state.password || "");
  if (!phone || !password) {
    state.loginErr = "Vui lòng nhập đầy đủ số điện thoại và mật khẩu.";
    draw();
    return;
  }
  var reqUid = currentUid();
  var gen = stateGen;
  state.loginBusy = true;
  state.loginErr = "";
  draw();
  try {
    var res = await ctx.api("/api/mobile/login", "POST", { phone: phone, password: password });
    if (gen !== stateGen || currentUid() !== reqUid) return;
    state.loginBusy = false;
    if (!res) {
      state.loginErr = "Không nhận được phản hồi từ máy chủ.";
      draw();
      return;
    }
    if (res.status === "authenticated") {
      state.password = "";
      showToast("Đã đăng nhập Tường nhà");
      await fetchStatus(true);
      return;
    }
    if (res.status === "otp_required") {
      state.loginStep = "otp";
      state.otpInfo = res;
      state.otpCode = "";
      state.loginErr = res.error_message ? String(res.error_message) : "";
      draw();
      return;
    }
    if (res.status === "secure_verification") {
      enterSecureVerification(res.secure_url);
      return;
    }
    state.loginErr = String(res.error_message || res.error || "Đăng nhập thất bại.");
  } catch (e) {
    if (gen !== stateGen || currentUid() !== reqUid || state.loginStep !== "secure_verification") return;
    state.loginBusy = false;
    state.loginErr = (e && e.message) ? String(e.message) : "Lỗi mạng khi đăng nhập.";
  }
  draw();
}

async function requestOtp(method) {
  if (state.loginBusy) return;
  var reqUid = currentUid();
  var gen = stateGen;
  state.loginBusy = true;
  state.loginErr = "";
  draw();
  try {
    var res = await ctx.api("/api/mobile/otp/request", "POST", { method: method });
    if (gen !== stateGen || currentUid() !== reqUid) return;
    state.loginBusy = false;
    if (!res || res.error) {
      state.loginErr = (res && res.error) ? String(res.error) : "Không gửi được yêu cầu OTP.";
    } else if (res.status === "secure_verification" || res.error_code === 2048 || res.secure_url) {
      state.otpInfo = res;
      enterSecureVerification(res.secure_url);
      return;
    } else {
      state.otpInfo = res;
      if (res.error_message) state.loginErr = String(res.error_message);
      else showToast(res.delivery_message || "Đã gửi yêu cầu OTP");
    }
  } catch (e) {
    if (gen !== stateGen || currentUid() !== reqUid || state.loginStep !== "secure_verification") return;
    state.loginBusy = false;
    state.loginErr = (e && e.message) ? String(e.message) : "Lỗi gửi yêu cầu OTP.";
  }
  draw();
}

async function verifyOtp() {
  if (state.loginBusy) return;
  var code = String(state.otpCode || "").trim();
  if (!code) {
    state.loginErr = "Vui lòng nhập mã OTP.";
    draw();
    return;
  }
  var reqUid = currentUid();
  var gen = stateGen;
  state.loginBusy = true;
  state.loginErr = "";
  draw();
  try {
    var res = await ctx.api("/api/mobile/otp/verify", "POST", { code: code });
    if (gen !== stateGen || currentUid() !== reqUid) return;
    state.loginBusy = false;
    if (!res) {
      state.loginErr = "Không nhận được phản hồi xác thực OTP.";
      draw();
      return;
    }
    if (res.status === "authenticated") {
      state.password = "";
      state.otpCode = "";
      state.otpInfo = null;
      showToast("Đã xác thực OTP và đăng nhập Tường nhà");
      await fetchStatus(true);
      return;
    }
    if (res.status === "secure_verification") {
      enterSecureVerification(res.secure_url);
      return;
    }
    state.loginErr = String(res.error_message || res.error || "Mã OTP không đúng hoặc đã hết hạn.");
  } catch (e) {
    if (gen !== stateGen || currentUid() !== reqUid || state.loginStep !== "secure_verification") return;
    state.loginBusy = false;
    state.loginErr = (e && e.message) ? String(e.message) : "Lỗi xác thực OTP.";
  }
  draw();
}

function enterSecureVerification(secureUrl) {
  stopSecurePolling();
  resetSecureVerificationState();
  state.loginStep = "secure_verification";
  state.secureUrl = String(secureUrl || "");
  state.loginErr = "";
  draw();
  if (safeExternalHttpsUrl(state.secureUrl)) {
    loadSecureQr(false);
  }
}

async function completeSecureOnce() {
  if (state.qrCompletedOnce || state.loginBusy) return;
  state.qrCompletedOnce = true;
  try {
    await completeSecure();
  } finally {
    if (state.loginStep === "secure_verification" && (!state.status || !state.status.logged_in)) {
      state.qrCompletedOnce = false;
    }
  }
}

async function loadSecureQuestion() {
  if (state.seqLoading || state.seqBusy || typeof ctx.api !== "function") return;
  var reqUid = currentUid();
  var gen = stateGen;
  state.seqLoading = true;
  state.seqErr = "";
  draw();
  try {
    var res = await ctx.api("/api/mobile/secure/question", "POST", {});
    if (gen !== stateGen || currentUid() !== reqUid || state.loginStep !== "secure_verification") return;
    state.seqLoading = false;
    if (!res) {
      state.seqStatus = "error";
      state.seqErr = "Không tải được danh sách bạn bè xác minh.";
    } else if (res.status === "already_verified") {
      stopSecurePolling();
      state.seqStatus = "already_verified";
      state.seqLoaded = true;
      draw();
      completeSecureOnce();
      return;
    } else if (res.status === "exhausted" || res.error_code === -1002) {
      state.seqStatus = "exhausted";
      state.seqLoaded = true;
      state.seqChoices = [];
      state.seqSelected = [];
      if (typeof res.enabled_qr === "boolean") state.seqEnabledQr = res.enabled_qr;
      state.seqErr = String(res.error_message || "Hãy sử dụng mã kích hoạt để tiếp tục đăng nhập") + " (Gợi ý: dùng mục 2 nhận mã qua SMS / cuộc gọi)";
    } else if (res.status === "question" || (Array.isArray(res.choices) && !res.error)) {
      state.seqStatus = "question";
      state.seqLoaded = true;
      state.seqChoices = Array.isArray(res.choices) ? res.choices : [];
      state.seqSelected = [];
      state.seqErr = "";
      if (typeof res.enabled_qr === "boolean") state.seqEnabledQr = res.enabled_qr;
    } else {
      state.seqStatus = String(res.status || "error");
      state.seqErr = String(res.error_message || res.error || "Không tải được câu hỏi bảo mật.");
    }
  } catch (e) {
    if (gen !== stateGen || currentUid() !== reqUid) return;
    state.seqLoading = false;
    state.seqStatus = "error";
    state.seqErr = (e && e.message) ? String(e.message) : "Lỗi tải câu hỏi bảo mật.";
  }
  draw();
}

function toggleSeqChoice(val) {
  if (state.seqBusy || state.loginBusy) return;
  var idx = state.seqSelected.indexOf(val);
  if (idx >= 0) {
    state.seqSelected.splice(idx, 1);
  } else {
    if (state.seqSelected.length >= 3) return;
    state.seqSelected.push(val);
  }
  draw();
}

async function submitSecureAnswer() {
  if (state.seqSelected.length !== 3 || state.seqBusy || state.loginBusy || typeof ctx.api !== "function") return;
  var reqUid = currentUid();
  var gen = stateGen;
  state.seqBusy = true;
  state.seqErr = "";
  draw();
  try {
    var res = await ctx.api("/api/mobile/secure/answer", "POST", { answers: state.seqSelected.slice() });
    if (gen !== stateGen || currentUid() !== reqUid || state.loginStep !== "secure_verification") return;
    state.seqBusy = false;
    if (!res) {
      state.seqErr = "Không nhận được phản hồi xác minh câu hỏi.";
    } else if (res.status === "verified" || res.verified === true) {
      stopSecurePolling();
      state.seqStatus = "verified";
      state.seqErr = "";
      draw();
      completeSecureOnce();
      return;
    } else if (res.status === "wrong_answer" || res.error_code === -1003) {
      state.seqStatus = "wrong_answer";
      state.seqErr = String(res.error_message || "Bạn đã trả lời sai câu hỏi bảo mật");
    } else if (res.status === "exhausted" || res.error_code === -1002) {
      state.seqStatus = "exhausted";
      state.seqErr = String(res.error_message || "Hãy sử dụng mã kích hoạt để tiếp tục đăng nhập") + " (Gợi ý: dùng mục 2 nhận mã qua SMS / cuộc gọi)";
    } else if (res.status === "session_invalid" || res.error_code === -2) {
      state.seqStatus = "session_invalid";
      state.seqErr = String(res.error_message || res.error || "Phiên xác minh đã hết hạn. Vui lòng đăng nhập lại.");
    } else {
      state.seqErr = String(res.error_message || res.error || "Xác minh câu hỏi bảo mật thất bại.");
    }
  } catch (e) {
    if (gen !== stateGen || currentUid() !== reqUid) return;
    state.seqBusy = false;
    state.seqErr = (e && e.message) ? String(e.message) : "Lỗi gửi câu trả lời bảo mật.";
  }
  draw();
}

async function requestSecureOtp(method) {
  if (state.secureOtpBusy || state.loginBusy || typeof ctx.api !== "function") return;
  var reqUid = currentUid();
  var gen = stateGen;
  state.secureOtpBusy = true;
  state.secureOtpErr = "";
  draw();
  try {
    var res = await ctx.api("/api/mobile/otp/request", "POST", { method: method });
    if (gen !== stateGen || currentUid() !== reqUid || state.loginStep !== "secure_verification") return;
    state.secureOtpBusy = false;
    if (res && res.sent === true) {
      stopSecurePolling();
      state.otpInfo = res;
      state.otpCode = "";
      state.loginStep = "otp";
      state.loginErr = "";
      state.secureOtpErr = "";
      draw();
      return;
    }
    state.secureOtpErr = String((res && (res.error_message || res.error || res.delivery_message)) || "Zalo từ chối gửi mã xác minh cho phiên này.");
  } catch (e) {
    if (gen !== stateGen || currentUid() !== reqUid) return;
    state.secureOtpBusy = false;
    state.secureOtpErr = (e && e.message) ? String(e.message) : "Lỗi gửi yêu cầu mã xác minh.";
  }
  draw();
}

async function loadSecureQr(forceNew) {
  if (typeof ctx.api !== "function") return;
  stopSecurePolling();
  var reqUid = currentUid();
  var gen = stateGen;
  var myPollGen = ++qrPollGen;
  state.qrLoading = true;
  state.qrErr = "";
  state.qrFriendName = "";
  state.qrCompletedOnce = false;
  if (forceNew) {
    state.qrImage = "";
    state.qrRemainSecs = 0;
    state.qrStatus = "";
  }
  draw();
  try {
    var res = await ctx.api("/api/mobile/secure/qr", "POST", { force_new: Boolean(forceNew) });
    if (gen !== stateGen || currentUid() !== reqUid || myPollGen !== qrPollGen || state.loginStep !== "secure_verification") {
      if (gen === stateGen && currentUid() === reqUid) {
        state.qrLoading = false;
        draw();
      }
      return;
    }
    state.qrLoading = false;
    var validImg = safeQrImageUrl(res && res.qr_image);
    if (!res || res.error || !validImg) {
      state.qrImage = "";
      state.qrStatus = "error";
      state.qrErr = String((res && (res.error_message || res.error)) || "Không tải được mã QR xác minh.");
      draw();
      return;
    }
    state.qrImage = validImg;
    state.qrRemainSecs = Math.max(0, Number(res.remain_secs) || 120);
    state.qrStatus = "waiting";
    state.qrErr = "";
    draw();
    startSecureQrPolling();
  } catch (e) {
    if (gen !== stateGen || currentUid() !== reqUid || myPollGen !== qrPollGen || state.loginStep !== "secure_verification") {
      if (gen === stateGen && currentUid() === reqUid) {
        state.qrLoading = false;
        draw();
      }
      return;
    }
    state.qrLoading = false;
    state.qrStatus = "error";
    state.qrErr = (e && e.message) ? String(e.message) : "Lỗi tải mã QR xác minh.";
    draw();
  }
}

function startSecureQrPolling() {
  if (qrPollTimer !== null) {
    clearInterval(qrPollTimer);
    qrPollTimer = null;
  }
  if (qrCountdownTimer !== null) {
    clearInterval(qrCountdownTimer);
    qrCountdownTimer = null;
  }
  var pollGen = ++qrPollGen;
  var reqUid = currentUid();
  var gen = stateGen;
  qrPollTimer = setInterval(function () {
    return pollSecureQrOnce(pollGen, reqUid, gen);
  }, 3000);
  qrCountdownTimer = setInterval(function () {
    if (pollGen !== qrPollGen || gen !== stateGen || currentUid() !== reqUid || state.loginStep !== "secure_verification") {
      stopSecurePolling();
      return;
    }
    if (state.qrRemainSecs > 0) {
      state.qrRemainSecs = Math.max(0, state.qrRemainSecs - 1);
    }
    if (state.qrRemainSecs <= 0) {
      state.qrStatus = "expired";
      state.qrErr = "Mã QR đã hết hạn.";
      stopSecurePolling();
      draw();
      return;
    }
    var cdEl = document.getElementById("tl-qr-countdown");
    if (cdEl) cdEl.textContent = "Hết hạn sau " + state.qrRemainSecs + " giây";
  }, 1000);
}

async function pollSecureQrOnce(pollGen, reqUid, gen) {
  if (qrPollInFlight) return;
  if (pollGen !== qrPollGen || stateGen !== gen || currentUid() !== reqUid) return;
  if (state.loginStep !== "secure_verification" || state.qrStatus !== "waiting") return;
  if (typeof document !== "undefined" && document.hidden === true) return;
  if (typeof ctx.api !== "function") return;
  qrPollInFlight = true;
  try {
    var res = await ctx.api("/api/mobile/secure/qr/status");
    if (pollGen !== qrPollGen || stateGen !== gen || currentUid() !== reqUid || state.loginStep !== "secure_verification") {
      return;
    }
    qrPollInFlight = false;
    if (!res) return;
    if (res.status === "scanned") {
      stopSecurePolling();
      state.qrStatus = "scanned";
      state.qrFriendName = String(res.ten_ban || "");
      state.qrErr = "";
      draw();
      completeSecureOnce();
      return;
    }
    if (res.status === "rejected") {
      stopSecurePolling();
      state.qrStatus = "rejected";
      state.qrFriendName = String(res.ten_ban || "");
      state.qrErr = String(res.error_message || "Bạn bè đã từ chối yêu cầu xác minh.");
      draw();
      return;
    }
    if (res.status === "expired") {
      stopSecurePolling();
      state.qrStatus = "expired";
      state.qrErr = String(res.error_message || "Mã QR đã hết hạn.");
      draw();
      return;
    }
  } catch (e) {
    if (pollGen === qrPollGen) qrPollInFlight = false;
  }
}

async function completeSecure() {
  if (state.loginBusy) return;
  var phone = String(state.phone || "").trim();
  var password = String(state.password || "");
  if (!phone || !password) {
    state.loginErr = "Thiếu số điện thoại hoặc mật khẩu. Hãy bấm «Quay lại» và đăng nhập lại.";
    draw();
    return;
  }
  var reqUid = currentUid();
  var gen = stateGen;
  state.loginBusy = true;
  state.loginErr = "";
  draw();
  try {
    var res = await ctx.api("/api/mobile/secure/complete", "POST", { phone: phone, password: password });
    if (gen !== stateGen || currentUid() !== reqUid || state.loginStep !== "secure_verification") return;
    state.loginBusy = false;
    if (!res) {
      state.loginErr = "Không nhận được phản hồi hoàn tất xác minh.";
      draw();
      return;
    }
    if (res.status === "authenticated") {
      stopSecurePolling();
      state.password = "";
      state.otpCode = "";
      state.secureUrl = "";
      showToast("Đã xác minh thiết bị và đăng nhập Tường nhà");
      await fetchStatus(true);
      return;
    }
    if (res.status === "secure_verification" || res.error_code === 2048 || res.secure_url) {
      state.secureUrl = String(res.secure_url || state.secureUrl || "");
      state.loginErr = "Thiết bị chưa được duyệt xong. Hãy duyệt trên điện thoại rồi bấm lại.";
      draw();
      return;
    }
    state.loginErr = String(res.error_message || res.error || "Hoàn tất xác minh chưa thành công. Thử lại sau khi đã duyệt.");
  } catch (e) {
    if (gen !== stateGen || currentUid() !== reqUid || state.loginStep !== "secure_verification") return;
    state.loginBusy = false;
    state.loginErr = (e && e.message) ? String(e.message) : "Lỗi hoàn tất xác minh.";
  }
  draw();
}

async function doMobileLogout() {
  var reqUid = currentUid();
  var gen = stateGen;
  var ok = await confirmAction("Đăng xuất phiên điện thoại khỏi Tường nhà? Phiên nhắn tin Web/PC vẫn giữ nguyên.");
  if (!ok || gen !== stateGen || currentUid() !== reqUid) return;
  try {
    var res = await ctx.api("/api/mobile/logout", "POST", {});
    if (gen !== stateGen || currentUid() !== reqUid) return;
    if (res && res.error) {
      showToast("Không đăng xuất được: " + res.error, 5000);
      return;
    }
    stopSecurePolling();
    stateGen++;
    feedSeq++;
    var keepRisk = false;
    state = makeInitialState();
    state.riskAck = keepRisk;
    state.status = { logged_in: false, connected: false };
    state.statusLoaded = true;
    if (typeof ctx.onMobileStatus === "function") ctx.onMobileStatus(state.status);
    closePostModal();
    showToast("Đã đăng xuất phiên điện thoại");
    updateSubHeader();
    draw();
  } catch (e) {
    if (gen !== stateGen || currentUid() !== reqUid) return;
    showToast("Lỗi đăng xuất: " + ((e && e.message) || "lỗi mạng"), 5000);
  }
}

async function submitPost() {
  if (state.composeBusy) return;
  var text = String(state.composeText || "");
  var privacy = state.composePrivacy === "friends" ? "friends" : "only_me";
  var file = state.selectedFile;
  if (!file && !text.trim()) {
    state.composeErr = "Vui lòng nhập nội dung hoặc chọn ảnh để đăng.";
    draw();
    return;
  }
  var reqUid = currentUid();
  var gen = stateGen;
  state.composeBusy = true;
  state.composeErr = "";
  draw();
  try {
    var res;
    if (file) {
      var form = new FormData();
      form.append("file", file, file.name || "photo.jpg");
      form.append("caption", text);
      form.append("privacy", privacy);
      res = await ctx.apiForm("/api/timeline/post_photo", form);
    } else {
      res = await ctx.api("/api/timeline/post", "POST", { text: text, privacy: privacy });
    }
    if (gen !== stateGen || currentUid() !== reqUid) return;
    state.composeBusy = false;
    if (!res || res.error) {
      state.composeErr = (res && res.error) ? String(res.error) : "Không đăng được bài viết.";
      draw();
      return;
    }
    state.composeText = "";
    state.selectedFile = null;
    state.composePrivacy = "only_me";
    state.composeErr = "";
    showToast("Đã đăng lên Tường nhà");
    await loadFeed(false);
  } catch (e) {
    if (gen !== stateGen || currentUid() !== reqUid) return;
    state.composeBusy = false;
    state.composeErr = (e && e.message) ? String(e.message) : "Lỗi mạng khi đăng bài.";
    draw();
  }
}

async function toggleReact(post) {
  var fid = postIdOf(post);
  if (!fid || typeof ctx.api !== "function") return;
  var reqUid = currentUid();
  var gen = stateGen;
  var wasLiked = Boolean(post.is_liked || post.isLiked);
  var nextLike = !wasLiked;
  var prevReactionId = Number(post.current_reaction_id != null ? post.current_reaction_id : (post.currentReactionId != null ? post.currentReactionId : (wasLiked ? 1 : 0)));
  try {
    var res = await ctx.api("/api/timeline/post/" + encodeURIComponent(fid) + "/react", "POST", {
      like: nextLike,
      current_reaction_id: prevReactionId,
    });
    if (gen !== stateGen || currentUid() !== reqUid) return;
    if (!res || res.error) {
      showToast("Không cập nhật được cảm xúc: " + ((res && res.error) || "lỗi phản hồi"), 4000);
      return;
    }
    var curCount = Number(post.like_count != null ? post.like_count : (post.likeCount || 0));
    var nextCount = typeof res.like_count === "number"
      ? res.like_count
      : Math.max(0, curCount + (nextLike ? 1 : -1));
    post.is_liked = nextLike;
    post.isLiked = nextLike;
    post.current_reaction_id = nextLike ? 1 : 0;
    post.currentReactionId = post.current_reaction_id;
    post.like_count = nextCount;
    post.likeCount = nextCount;
    draw();
    if (state.activePost && postIdOf(state.activePost) === fid) {
      loadPostLikers(fid);
    }
  } catch (e) {
    if (gen !== stateGen || currentUid() !== reqUid) return;
    showToast("Lỗi cảm xúc: " + ((e && e.message) || "lỗi mạng"), 4000);
  }
}

async function deletePost(post) {
  var fid = postIdOf(post);
  if (!fid) return;
  var reqUid = currentUid();
  var gen = stateGen;
  var ok = await confirmAction("Xoá bài viết này khỏi Tường nhà?");
  if (!ok || gen !== stateGen || currentUid() !== reqUid) return;
  try {
    var res = await ctx.api("/api/timeline/post/" + encodeURIComponent(fid) + "/delete", "POST", {});
    if (gen !== stateGen || currentUid() !== reqUid) return;
    if (!res || res.error) {
      showToast("Không xoá được bài viết: " + ((res && res.error) || "lỗi phản hồi"), 5000);
      return;
    }
    state.posts = state.posts.filter(function (p) { return postIdOf(p) !== fid; });
    if (state.activePost && postIdOf(state.activePost) === fid) closePostModal();
    showToast("Đã xoá bài viết");
    draw();
  } catch (e) {
    if (gen !== stateGen || currentUid() !== reqUid) return;
    showToast("Lỗi xoá bài: " + ((e && e.message) || "lỗi mạng"), 5000);
  }
}

async function loadPostComments(fid, append) {
  if (!fid || typeof ctx.api !== "function") return;
  if (append && (!state.commentsCursor || state.commentsLoading)) return;
  var mGen = modalGen;
  state.commentsLoading = true;
  state.commentsErr = "";
  renderModalBody();
  try {
    var url = "/api/timeline/post/" + encodeURIComponent(fid) + "/comments";
    if (append && state.commentsCursor) {
      url += "?cursor=" + encodeURIComponent(String(state.commentsCursor));
    }
    var res = await ctx.api(url);
    if (mGen !== modalGen || !state.activePost || postIdOf(state.activePost) !== fid) {
      return;
    }
    state.commentsLoading = false;
    if (!res || res.error) {
      state.commentsErr = (res && res.error) ? String(res.error) : "Không tải được bình luận.";
    } else {
      var list = Array.isArray(res.comments) ? res.comments : (Array.isArray(res.items) ? res.items : []);
      state.comments = append ? state.comments.concat(list) : list;
      var rawCursor = res.next_cursor != null ? res.next_cursor : (res.nextCursor != null ? res.nextCursor : null);
      state.commentsCursor = (rawCursor && rawCursor !== 0 && rawCursor !== "0") ? rawCursor : null;
      state.commentsHasMore = typeof res.has_more === "boolean"
        ? res.has_more
        : (typeof res.hasMore === "boolean" ? res.hasMore : Boolean(state.commentsCursor));
    }
  } catch (e) {
    if (mGen !== modalGen || !state.activePost || postIdOf(state.activePost) !== fid) {
      return;
    }
    state.commentsLoading = false;
    state.commentsErr = (e && e.message) ? String(e.message) : "Lỗi tải bình luận.";
  }
  renderModalBody();
}

async function loadPostLikers(fid) {
  if (!fid || typeof ctx.api !== "function") return;
  var mGen = modalGen;
  state.likersLoading = true;
  state.likersErr = "";
  renderModalBody();
  try {
    var res = await ctx.api("/api/timeline/post/" + encodeURIComponent(fid) + "/reactions");
    if (mGen !== modalGen || !state.activePost || postIdOf(state.activePost) !== fid) {
      return;
    }
    state.likersLoading = false;
    if (!res || res.error) {
      state.likersErr = (res && res.error) ? String(res.error) : "Không tải được lượt thích.";
    } else {
      var list = Array.isArray(res.users) ? res.users
        : (Array.isArray(res.list) ? res.list
        : (Array.isArray(res.reactions) ? res.reactions
        : (Array.isArray(res.items) ? res.items : [])));
      state.likers = list;
    }
  } catch (e) {
    if (mGen !== modalGen || !state.activePost || postIdOf(state.activePost) !== fid) {
      return;
    }
    state.likersLoading = false;
    state.likersErr = (e && e.message) ? String(e.message) : "Lỗi tải lượt thích.";
  }
  renderModalBody();
}

async function submitComment() {
  if (!state.activePost || state.commentBusy) return;
  var fid = postIdOf(state.activePost);
  var text = String(state.commentInput || "").trim();
  if (!fid || !text) return;
  var mGen = modalGen;
  state.commentBusy = true;
  state.commentsErr = "";
  renderModalBody();
  try {
    var res = await ctx.api("/api/timeline/post/" + encodeURIComponent(fid) + "/comment", "POST", { text: text });
    if (mGen !== modalGen || !state.activePost || postIdOf(state.activePost) !== fid) {
      return;
    }
    state.commentBusy = false;
    if (!res || res.error) {
      state.commentsErr = (res && res.error) ? String(res.error) : "Không gửi được bình luận.";
      renderModalBody();
      return;
    }
    state.commentInput = "";
    var curCount = Number(state.activePost.comment_count != null ? state.activePost.comment_count : (state.activePost.commentCount || 0));
    state.activePost.comment_count = curCount + 1;
    state.activePost.commentCount = curCount + 1;
    await loadPostComments(fid, false);
    if (mGen !== modalGen) return;
    draw();
  } catch (e) {
    if (mGen !== modalGen || !state.activePost || postIdOf(state.activePost) !== fid) {
      return;
    }
    state.commentBusy = false;
    state.commentsErr = (e && e.message) ? String(e.message) : "Lỗi gửi bình luận.";
    renderModalBody();
  }
}

function closePostModal() {
  modalGen++;
  state.activePost = null;
  state.activePostLoading = false;
  state.activePostErr = "";
  state.comments = [];
  state.commentsCursor = null;
  state.commentsHasMore = false;
  state.commentsLoading = false;
  state.commentsErr = "";
  state.commentInput = "";
  state.commentBusy = false;
  state.likers = [];
  state.likersLoading = false;
  state.likersErr = "";
  var old = document.getElementById("tl-modal");
  if (old && typeof old.remove === "function") old.remove();
}

function openPostModal(post, focusSection) {
  var fid = postIdOf(post);
  if (!fid) return;
  modalGen++;
  state.activePost = post;
  state.activePostLoading = false;
  state.activePostErr = "";
  state.comments = [];
  state.commentsCursor = null;
  state.commentsHasMore = false;
  state.commentsLoading = false;
  state.commentsErr = "";
  state.commentInput = "";
  state.commentBusy = false;
  state.likers = [];
  state.likersLoading = false;
  state.likersErr = "";
  ensureModalElement();
  renderModalBody();
  loadPostLikers(fid);
  if (focusSection !== "likers_only") loadPostComments(fid, false);
}

async function openPostByFid(fid) {
  var idStr = fid != null ? String(fid) : "";
  if (!idStr) return;
  modalGen++;
  var mGen = modalGen;
  var placeholder = { fid: idStr };
  state.activePost = placeholder;
  state.activePostLoading = true;
  state.activePostErr = "";
  state.comments = [];
  state.commentsCursor = null;
  state.commentsHasMore = false;
  state.commentsLoading = false;
  state.commentsErr = "";
  state.commentInput = "";
  state.commentBusy = false;
  state.likers = [];
  state.likersLoading = false;
  state.likersErr = "";
  ensureModalElement();
  renderModalBody();
  loadPostLikers(idStr);
  loadPostComments(idStr, false);
  if (typeof ctx.api !== "function") {
    if (mGen !== modalGen || state.activePost !== placeholder) return;
    state.activePostLoading = false;
    state.activePostErr = "Không tải được chi tiết bài viết.";
    renderModalBody();
    return;
  }
  try {
    var res = await ctx.api("/api/timeline/post/" + encodeURIComponent(idStr));
    if (mGen !== modalGen || state.activePost !== placeholder) return;
    state.activePostLoading = false;
    if (!res || res.error) {
      state.activePostErr = (res && res.error) ? String(res.error) : "Không tải được chi tiết bài viết.";
    } else {
      var detail = (res && (res.post || res.data)) || res;
      if (!detail || typeof detail !== "object") detail = { fid: idStr };
      else if (detail.fid == null && detail.id == null) detail = Object.assign({ fid: idStr }, detail);
      state.activePost = detail;
    }
  } catch (e) {
    if (mGen !== modalGen || state.activePost !== placeholder) return;
    state.activePostLoading = false;
    state.activePostErr = (e && e.message) ? String(e.message) : "Lỗi tải chi tiết bài viết.";
  }
  renderModalBody();
}

function ensureModalElement() {
  var dlg = document.getElementById("tl-modal");
  if (dlg) return dlg;
  dlg = h("div", {
    id: "tl-modal",
    class: "fwd-dlg tl-modal",
    role: "dialog",
    "aria-modal": "true",
    "aria-label": "Chi tiết bài viết Tường nhà",
  });
  dlg.addEventListener("click", function (e) {
    if (e && e.target === dlg) closePostModal();
  });
  if (document.body) document.body.append(dlg);
  return dlg;
}

function renderModalBody() {
  var dlg = document.getElementById("tl-modal");
  if (!dlg || !state.activePost) return;
  var post = state.activePost;
  var fid = postIdOf(post);
  var authorName = postAuthorName(post);
  var created = formatTime(post.created_at_ms || post.createdAtMs || post.created_at || post.ts);
  var caption = String(post.caption || post.text || post.content || "");
  var photos = postPhotosOf(post);

  var likersNode;
  if (state.likersLoading && !state.likers.length) {
    likersNode = h("p", { class: "inote" }, "Đang tải lượt thích…");
  } else if (state.likersErr) {
    likersNode = h("p", { class: "notice bad" }, state.likersErr);
  } else if (!state.likers.length) {
    likersNode = h("p", { class: "inote" }, "Chưa có lượt thích.");
  } else {
    likersNode = h("div", { class: "tl-likers-list" },
      state.likers.map(function (u) {
        var name = String((u && (u.display_name || u.dpn || u.name || u.author_name)) || (u && u.uid ? "UID " + u.uid : "Người dùng"));
        var av = (u && (u.avatar_url || u.avt || u.avatar)) || "";
        return h("span", { class: "tl-liker-chip" },
          makeAvatar(av, name, u && u.uid, "xs"),
          h("span", {}, name));
      }));
  }

  var commentsNode;
  if (state.commentsLoading && !state.comments.length) {
    commentsNode = h("p", { class: "inote" }, "Đang tải bình luận…");
  } else if (!state.comments.length) {
    commentsNode = h("p", { class: "inote" }, "Chưa có bình luận nào.");
  } else {
    commentsNode = h("div", { class: "tl-comments-list" },
      state.comments.map(function (c) {
        var cAuthor = String((c && (c.author_name || c.authorName || c.display_name || c.dpn || c.name)) || "Người dùng");
        var cAv = (c && (c.author_avatar_url || c.authorAvatarUrl || c.author_avatar || c.avatar_url || c.avatar)) || "";
        var cUid = (c && (c.author_uid != null ? c.author_uid : c.uid)) || "";
        var cTime = formatTime(c && (c.created_at_ms || c.createdAtMs || c.cts || c.time));
        var cReply = String((c && (c.reply_to_name || c.replyToName)) || "");
        var cText = String((c && (c.text || c.comment || c.content)) || "");
        return h("div", { class: "tl-comment-item" },
          makeAvatar(cAv, cAuthor, cUid, "sm"),
          h("div", { class: "tl-comment-body" },
            h("div", { class: "tl-comment-meta" },
              h("strong", {}, cAuthor),
              cReply ? h("span", { class: "tl-comment-reply" }, " → " + cReply) : null,
              cTime ? h("span", { class: "tl-comment-time" }, " · " + cTime) : null),
            h("div", { class: "tl-comment-text" }, cText)));
      }));
  }

  var commentIn = h("input", {
    id: "tl-comment-in",
    type: "text",
    placeholder: "Viết bình luận…",
    oninput: function (e) { state.commentInput = e.target.value; },
  });
  commentIn.value = state.commentInput;
  var commentSubmitBtn = h("button", {
    id: "tl-comment-submit",
    type: "submit",
    class: "btn sm primary",
  }, state.commentBusy ? "Đang gửi…" : "Gửi");
  commentSubmitBtn.disabled = Boolean(state.commentBusy);
  var commentForm = h("form", {
    class: "tl-comment-form",
    onsubmit: function (e) {
      e.preventDefault();
      if (commentIn && commentIn.value !== undefined) state.commentInput = commentIn.value;
      submitComment();
    },
  },
    commentIn,
    commentSubmitBtn);

  var commentsMoreBtn = null;
  if (state.commentsHasMore) {
    commentsMoreBtn = h("button", {
      id: "tl-comments-more",
      type: "button",
      class: "btn sm",
      onclick: function () { loadPostComments(fid, true); },
    }, state.commentsLoading ? "Đang tải…" : "Tải thêm bình luận");
    commentsMoreBtn.disabled = Boolean(state.commentsLoading);
  }

  var modalTitle = (state.activePostLoading || state.activePostErr)
    ? "Chi tiết bài viết"
    : ("Bài viết của " + authorName);
  var postNode;
  if (state.activePostLoading) {
    postNode = h("div", { class: "tl-modal-post" },
      h("p", { class: "inote" }, "Đang tải chi tiết bài viết…"));
  } else if (state.activePostErr) {
    postNode = h("div", { class: "tl-modal-post" },
      h("p", { class: "notice bad" }, state.activePostErr));
  } else {
    postNode = h("div", { class: "tl-modal-post" },
      created ? h("div", { class: "tl-author-time" }, created) : null,
      caption ? h("div", { class: "tl-caption" }, caption) : null,
      photos.length ? h("div", { class: "tl-photo-grid" + (photos.length === 1 ? " single" : "") },
        photos.map(function (u) {
          return h("img", { class: "tl-photo", src: u, alt: "", loading: "lazy", referrerpolicy: "no-referrer" });
        })) : null);
  }

  var box = h("div", { class: "fwd-box tl-modal-box" },
    h("div", { class: "tl-modal-head" },
      h("div", { class: "tl-modal-title" }, modalTitle),
      h("button", {
        id: "tl-modal-close",
        type: "button",
        class: "btn sm",
        onclick: closePostModal,
      }, "Đóng")),
    h("div", { class: "tl-modal-scroll" },
      postNode,
      h("div", { class: "tl-modal-sec", id: "tl-modal-likers" },
        h("h4", {}, "Người đã thích"),
        likersNode),
      h("div", { class: "tl-modal-sec", id: "tl-modal-comments" },
        h("h4", {}, "Bình luận"),
        state.commentsErr ? h("p", { class: "notice bad" }, state.commentsErr) : null,
        commentsNode,
        commentsMoreBtn)),
    commentForm);

  dlg.replaceChildren(box);
}

function drawNotificationStrip() {
  var strip = document.getElementById("tl-notif-strip");
  if (!strip) return;
  if (!state.notifications.length) {
    strip.replaceChildren(
      h("div", { class: "tl-notif-head" }, h("span", { class: "tl-notif-title" }, "Thông báo trực tiếp")),
      h("p", { class: "inote", style: "margin:0" }, "Chưa có tương tác mới.")
    );
    return;
  }
  strip.replaceChildren(
    h("div", { class: "tl-notif-head" },
      h("span", { class: "tl-notif-title" }, "Thông báo trực tiếp (" + state.notifications.length + ")")),
    h("div", { class: "tl-notif-list" },
      state.notifications.slice(0, 10).map(function (n) {
        var fid = n && (n.feed_id != null ? n.feed_id : (n.fid != null ? n.fid : n.post_id));
        var actor = String((n && (n.actor_name || n.author_name || n.sender_name || n.dpn || n.name)) || (n && n.from_uid ? "UID " + n.from_uid : "Ai đó"));
        var text = String((n && (n.message || n.text || n.body || n.summary || n.action)) || "có tương tác mới");
        var t = (n && n.time_label) ? String(n.time_label) : formatTime(n && (n.created_at_ms || n.ts || n.time));
        return h("button", {
          type: "button",
          class: "tl-notif-item",
          onclick: function () {
            if (!fid) return;
            var found = state.posts.find(function (p) { return postIdOf(p) === String(fid); });
            if (found) openPostModal(found);
            else openPostByFid(String(fid));
          },
        },
          h("span", { class: "tl-notif-actor" }, actor),
          h("span", { class: "tl-notif-msg" }, " " + text),
          t ? h("span", { class: "tl-notif-time" }, " · " + t) : null);
      }))
  );
}

function renderLoginView() {
  if (state.loginStep !== "secure_verification") {
    stopSecurePolling();
  }
  var wrap = h("div", { class: "tl-wrap" });
  wrap.append(
    h("div", { class: "tl-warn", role: "alert" },
      h("strong", {}, WARNING_TEXT),
      h("p", { class: "tl-warn-sub" }, "Khuyên dùng tài khoản thử hoặc tài khoản phụ trước khi đăng nhập."))
  );

  if (state.statusErr) {
    wrap.append(h("div", { class: "card wide" },
      h("p", { class: "notice bad", style: "margin:0" }, state.statusErr),
      h("button", { class: "btn sm", type: "button", style: "margin-top:.5rem", onclick: function () { fetchStatus(true); } }, "Thử lại")));
  }

  if (state.loginStep === "secure_verification") {
    var safeSecUrl = safeExternalHttpsUrl(state.secureUrl);
    var safeQrImg = safeQrImageUrl(state.qrImage);

    var seqLoadBtn = h("button", {
      id: "tl-seq-load",
      type: "button",
      class: "btn sm",
      onclick: function () { loadSecureQuestion(); },
    }, state.seqLoading ? "Đang tải…" : (state.seqLoaded ? "Tải lại danh sách" : "Tải danh sách bạn bè"));
    seqLoadBtn.disabled = Boolean(state.seqLoading || state.seqBusy || state.loginBusy);

    var seqChoicesNode = null;
    if (state.seqChoices.length) {
      var seqSubmitBtn = h("button", {
        id: "tl-seq-submit",
        type: "button",
        class: "btn primary sm",
        onclick: function () { submitSecureAnswer(); },
      }, state.seqBusy ? "Đang xác minh…" : "Xác nhận 3 bạn bè");
      seqSubmitBtn.disabled = Boolean(state.seqSelected.length !== 3 || state.seqBusy || state.loginBusy);

      seqChoicesNode = h("div", { class: "tl-seq-wrap" },
        h("div", { class: "tl-seq-grid" },
          state.seqChoices.map(function (c) {
            var cVal = c && (c.value != null ? c.value : (c.id != null ? c.id : (c.uid != null ? c.uid : "")));
            var cTitle = String((c && (c.title || c.name || c.display_name)) || cVal || "Bạn bè");
            var cThumb = safeExternalHttpsUrl(c && c.thumb);
            var isSel = state.seqSelected.indexOf(cVal) >= 0;
            var choiceBtn = h("button", {
              type: "button",
              class: "tl-seq-choice" + (isSel ? " is-selected" : ""),
              "data-seq-value": String(cVal),
              "aria-pressed": String(isSel),
              onclick: (function (val) {
                return function () { toggleSeqChoice(val); };
              })(cVal),
            },
              cThumb
                ? h("img", { class: "tl-seq-thumb", src: cThumb, referrerpolicy: "no-referrer", alt: "" })
                : h("span", { class: "tl-seq-thumb" }, initialsOf(cTitle)),
              h("span", { class: "tl-seq-name" }, cTitle));
            choiceBtn.disabled = Boolean(state.seqBusy || state.loginBusy);
            return choiceBtn;
          })),
        h("p", { class: "inote tl-seq-counter" }, "Đã chọn " + state.seqSelected.length + "/3"),
        seqSubmitBtn);
    }

    var secOtpMethods = [
      ["sms", "Nhận mã qua SMS"],
      ["call", "Nhận mã qua cuộc gọi"],
      ["recent_device", "Xác nhận điện thoại cũ"],
    ];

    var qrStatusNode = null;
    if (state.qrStatus === "scanned") {
      var friendMsg = state.qrFriendName
        ? (state.qrFriendName + " đã xác nhận, đang đăng nhập…")
        : "Bạn bè đã xác nhận, đang đăng nhập…";
      qrStatusNode = h("p", { id: "tl-qr-status", class: "notice" }, friendMsg);
    } else if (state.qrStatus === "rejected") {
      qrStatusNode = h("p", { id: "tl-qr-status", class: "notice bad", role: "alert" }, state.qrErr || "Bạn bè đã từ chối yêu cầu xác minh.");
    } else if (state.qrStatus === "expired") {
      qrStatusNode = h("p", { id: "tl-qr-status", class: "notice bad", role: "alert" }, state.qrErr || "Mã QR đã hết hạn.");
    } else if (state.qrStatus === "error" || state.qrErr) {
      qrStatusNode = h("p", { id: "tl-qr-status", class: "notice bad", role: "alert" }, state.qrErr || "Không tải được mã QR xác minh.");
    } else if (state.qrStatus === "waiting") {
      qrStatusNode = h("p", { id: "tl-qr-status", class: "inote" }, "Đang chờ bạn bè quét mã QR…");
    }

    var showQrRefresh = !state.qrLoading && (state.qrStatus === "rejected" || state.qrStatus === "expired" || state.qrStatus === "error" || (Boolean(safeSecUrl) && !safeQrImg));
    var qrRefreshBtn = null;
    if (showQrRefresh) {
      qrRefreshBtn = h("button", {
        id: "tl-qr-refresh",
        type: "button",
        class: "btn sm",
        onclick: function () { loadSecureQr(true); },
      }, "Lấy mã mới");
      qrRefreshBtn.disabled = Boolean(state.qrLoading || state.loginBusy);
    }

    var completeBtn = h("button", {
      type: "button",
      class: "btn primary sm",
      onclick: function () { completeSecure(); },
    }, state.loginBusy ? "Đang hoàn tất…" : "Hoàn tất (đã duyệt trên điện thoại)");
    completeBtn.disabled = Boolean(state.loginBusy);

    wrap.append(h("div", { class: "card wide tl-login-card" },
      h("h3", {}, "Xác minh bảo mật Zalo"),
      h("div", { class: "tl-secure-section" },
        h("h4", {}, "1. Chọn 3 người bạn trò chuyện gần đây nhất"),
        h("div", { class: "tl-login-acts" }, seqLoadBtn),
        seqChoicesNode,
        state.seqErr ? h("p", { id: "tl-seq-err", class: "notice bad", role: "alert" }, state.seqErr) : null),
      h("div", { class: "tl-secure-section" },
        h("h4", {}, "2. Nhận mã qua SMS / cuộc gọi / điện thoại cũ"),
        h("div", { class: "tl-otp-methods" },
          secOtpMethods.map(function (m) {
            var mb = h("button", {
              type: "button",
              class: "btn sm",
              "data-secure-otp-method": m[0],
              onclick: (function (method) {
                return function () { requestSecureOtp(method); };
              })(m[0]),
            }, m[1]);
            mb.disabled = Boolean(state.secureOtpBusy || state.loginBusy);
            return mb;
          })),
        state.secureOtpErr ? h("p", { id: "tl-secure-otp-err", class: "notice bad", role: "alert" }, state.secureOtpErr) : null),
      h("div", { class: "tl-secure-section" },
        h("h4", {}, "3. Nhờ bạn bè quét mã QR"),
        h("p", { class: "inote" }, "Nhờ một người bạn quét mã QR này bằng Zalo (mở Zalo → biểu tượng quét QR. Không quét bằng camera điện thoại, không tự quét bằng chính tài khoản đang đăng nhập)."),
        h("ol", { class: "tl-qr-conds" },
          h("li", {}, "Đã là bạn bè Zalo trên 15 ngày"),
          h("li", {}, "Không bị khoá tài khoản do vi phạm trong 15 ngày"),
          h("li", {}, "Không hỗ trợ người khác đăng nhập trong 15 ngày")),
        h("div", { class: "tl-qr-box" },
          state.qrLoading ? h("p", { class: "inote" }, "Đang tải mã QR xác minh…") : null,
          (!state.qrLoading && safeQrImg)
            ? h("img", {
                id: "tl-secure-qr-img",
                class: "tl-qr-img",
                src: safeQrImg,
                alt: "Mã QR xác minh Zalo",
                referrerpolicy: "no-referrer",
              })
            : null,
          (state.qrStatus === "waiting" && state.qrRemainSecs > 0)
            ? h("p", { id: "tl-qr-countdown", class: "inote" }, "Hết hạn sau " + state.qrRemainSecs + " giây")
            : null,
          qrStatusNode,
          qrRefreshBtn)),
      state.loginErr ? h("p", { id: "tl-login-err", class: "notice bad", role: "alert" }, state.loginErr) : null,
      h("div", { class: "tl-login-acts" },
        completeBtn,
        h("button", { type: "button", class: "btn sm", onclick: function () { fetchStatus(true); } }, "Kiểm tra lại"),
        h("button", {
          type: "button",
          class: "btn sm",
          onclick: function () {
            stateGen++;
            state.loginBusy = false;
            stopSecurePolling();
            resetSecureVerificationState();
            state.loginStep = "password";
            state.secureUrl = "";
            state.loginErr = "";
            draw();
          },
        }, "Quay lại")),
      h("div", { class: "tl-secure-fallback" },
        safeSecUrl
          ? h("div", { class: "tl-secure-box" },
              h("p", { class: "inote" }, "Hoặc mở liên kết xác minh chính thức (HTTPS):"),
              h("a", {
                id: "tl-secure-link",
                class: "btn sm",
                href: safeSecUrl,
                target: "_blank",
                rel: "noopener noreferrer",
              }, "Mở liên kết xác minh"))
          : h("p", { class: "notice bad", role: "alert" }, "Liên kết xác minh bảo mật không hợp lệ (không phải HTTPS), đã chặn liên kết."))));
    return wrap;
  }

  if (state.loginStep === "otp") {
    var info = state.otpInfo || {};
    var methods = [
      ["sms", "Nhận OTP qua SMS"],
      ["call", "Nhận OTP qua cuộc gọi"],
      ["recent_device", "Xác nhận thiết bị gần đây"],
    ];
    var otpIn = h("input", {
      id: "tl-otp-code",
      type: "text",
      inputmode: "numeric",
      autocomplete: "one-time-code",
      placeholder: "Nhập mã OTP",
      oninput: function (e) { state.otpCode = e.target.value; },
    });
    otpIn.value = state.otpCode;
    var otpVerifyBtn = h("button", {
      id: "tl-otp-verify",
      type: "submit",
      class: "btn primary",
    }, state.loginBusy ? "Đang xác thực…" : "Xác nhận OTP");
    otpVerifyBtn.disabled = Boolean(state.loginBusy);
    wrap.append(h("div", { class: "card wide tl-login-card" },
      h("h3", {}, "Xác thực OTP điện thoại"),
      info.delivery_message ? h("p", { class: "inote" }, String(info.delivery_message)) : null,
      info.sms_content_hint ? h("p", { class: "notice", id: "tl-otp-hint" }, String(info.sms_content_hint)) : null,
      info.sms_gateway ? h("p", { class: "inote" }, "Đầu số: " + String(info.sms_gateway)) : null,
      h("div", { class: "tl-otp-methods" },
        methods.map(function (m) {
          var mb = h("button", {
            type: "button",
            class: "btn sm",
            "data-otp-method": m[0],
            onclick: function () { requestOtp(m[0]); },
          }, m[1]);
          mb.disabled = Boolean(state.loginBusy);
          return mb;
        })),
      h("form", {
        class: "tl-login-form",
        onsubmit: function (e) {
          e.preventDefault();
          if (otpIn && otpIn.value !== undefined) state.otpCode = otpIn.value;
          verifyOtp();
        },
      },
        h("div", { class: "field" },
          h("label", { for: "tl-otp-code" }, "Mã OTP"),
          otpIn),
        state.loginErr ? h("p", { class: "notice bad", id: "tl-login-err", role: "alert" }, state.loginErr) : null,
        h("div", { class: "tl-login-acts" },
          otpVerifyBtn,
          h("button", {
            type: "button",
            class: "btn sm",
            onclick: function () { state.loginStep = "password"; state.loginErr = ""; draw(); },
          }, "Quay lại")))));
    return wrap;
  }

  var ackBox = h("input", {
    id: "tl-risk-ack",
    type: "checkbox",
    onchange: function (e) {
      state.riskAck = Boolean(e.target.checked);
      var btn = document.getElementById("tl-login-submit");
      if (btn) btn.disabled = !state.riskAck || state.loginBusy;
    },
  });
  ackBox.checked = Boolean(state.riskAck);
  var phoneIn = h("input", {
    id: "tl-phone",
    type: "tel",
    autocomplete: "username",
    placeholder: "09xxxxxxxx",
    oninput: function (e) { state.phone = e.target.value; },
  });
  phoneIn.value = state.phone;
  var passIn = h("input", {
    id: "tl-password",
    type: "password",
    autocomplete: "current-password",
    placeholder: "Mật khẩu Zalo",
    oninput: function (e) { state.password = e.target.value; },
  });
  passIn.value = state.password;
  var loginSubmitBtn = h("button", {
    id: "tl-login-submit",
    type: "submit",
    class: "btn primary",
  }, state.loginBusy ? "Đang đăng nhập…" : "Đăng nhập điện thoại");
  loginSubmitBtn.disabled = !state.riskAck || state.loginBusy;

  wrap.append(h("div", { class: "card wide tl-login-card" },
    h("h3", {}, "Đăng nhập tài khoản điện thoại cho Tường nhà"),
    h("form", {
      class: "tl-login-form",
      onsubmit: function (e) {
        e.preventDefault();
        if (phoneIn && phoneIn.value !== undefined) state.phone = phoneIn.value;
        if (passIn && passIn.value !== undefined) state.password = passIn.value;
        submitLogin();
      },
    },
      h("label", { class: "tl-risk-label", for: "tl-risk-ack" },
        ackBox,
        h("span", {}, RISK_ACK_LABEL)),
      h("div", { class: "field" },
        h("label", { for: "tl-phone" }, "Số điện thoại Zalo"),
        phoneIn),
      h("div", { class: "field" },
        h("label", { for: "tl-password" }, "Mật khẩu"),
        passIn),
      state.loginErr ? h("p", { class: "notice bad", id: "tl-login-err", role: "alert" }, state.loginErr) : null,
      h("div", { class: "tl-login-acts" },
        loginSubmitBtn))));
  return wrap;
}

function renderPostCard(post) {
  if (!post || typeof post !== "object") return null;
  var fid = postIdOf(post);
  var authorUid = postAuthorUid(post);
  var authorName = postAuthorName(post);
  var authorAv = postAuthorAvatar(post);
  var timeLabel = formatTime(post.created_at_ms || post.createdAtMs || post.created_at || post.ts);
  var privacyLabel = postPrivacyLabel(post);
  var caption = String(post.caption || post.text || post.content || "");
  var photos = postPhotosOf(post);
  var ftype = postFtype(post);
  var groupTitle = String(post.group_title || post.groupTitle || "");
  var isLiked = Boolean(post.is_liked || post.isLiked);
  var likeCount = Number(post.like_count != null ? post.like_count : (post.likeCount || 0));
  var commentCount = Number(post.comment_count != null ? post.comment_count : (post.commentCount || 0));
  var isMine = Boolean(authorUid && state.status && state.status.uid != null && authorUid === String(state.status.uid));

  var tfInfo = post.typofeed_info || null;
  var bgRaw = tfInfo && tfInfo.bg_color != null ? tfInfo.bg_color : (post.bg_color != null ? post.bg_color : post.background_color);
  var fgRaw = tfInfo && tfInfo.text_color != null ? tfInfo.text_color : (post.text_color != null ? post.text_color : post.textColor);
  var bgCss = argbToCss(bgRaw);
  var fgCss = argbToCss(fgRaw);
  var isTypo = Boolean((post.typofeed && post.typofeed !== 0) || tfInfo || bgCss);

  var contentNode = null;
  if (caption) {
    if (isTypo) {
      var typoParts = [];
      if (bgCss) typoParts.push("background:" + bgCss);
      if (fgCss) typoParts.push("color:" + fgCss);
      contentNode = h("div", { class: "tl-typofeed", style: typoParts.join(";") }, caption);
    } else {
      contentNode = h("div", { class: "tl-caption" }, caption);
    }
  }

  var photosNode = photos.length
    ? h("div", { class: "tl-photo-grid" + (photos.length === 1 ? " single" : "") },
        photos.map(function (u) {
          return h("img", {
            class: "tl-photo",
            src: u,
            alt: "",
            loading: "lazy",
            referrerpolicy: "no-referrer",
            onclick: function () { openPostModal(post); },
          });
        }))
    : null;

  var linkObj = post.link_preview || post.link || null;
  var linkNode = null;
  if (ftype === 7 || linkObj) {
    var lUrlRaw = (linkObj && (linkObj.url || linkObj.href)) || post.link_url || "";
    var lTitle = String((linkObj && (linkObj.title || linkObj.name)) || post.link_title || lUrlRaw || "Liên kết");
    var lDesc = String((linkObj && (linkObj.desc || linkObj.description || linkObj.source)) || post.link_desc || "");
    var lThumb = timelineImgUrl((linkObj && (linkObj.thumb || linkObj.image || linkObj.thumbnail || linkObj.thumb_url)) || post.link_thumb || "");
    var safeLink = safeExternalHttpsUrl(lUrlRaw);
    var linkInner = h("div", { class: "tl-link-card" },
      lThumb ? h("img", { class: "tl-link-thumb", src: lThumb, alt: "", loading: "lazy", referrerpolicy: "no-referrer" }) : null,
      h("div", { class: "tl-link-info" },
        h("div", { class: "tl-link-title" }, lTitle),
        lDesc ? h("div", { class: "tl-link-desc" }, lDesc) : null,
        safeLink ? h("a", { class: "tl-link-url", href: safeLink, target: "_blank", rel: "noopener noreferrer" }, safeLink) : null));
    linkNode = linkInner;
  }

  var videoNode = null;
  if (ftype === 17 || post.video || post.has_video) {
    var vDur = post.video_duration || (post.video && post.video.duration) || "";
    var vThumb = timelineImgUrl((post.video && post.video.thumb) || "");
    videoNode = h("div", { class: "tl-video-card" },
      vThumb ? h("img", { class: "tl-link-thumb", src: vThumb, alt: "", loading: "lazy", referrerpolicy: "no-referrer" }) : null,
      h("span", { class: "tl-video-badge" }, "Video"),
      h("span", {}, "Video trên Tường nhà" + (vDur ? " (" + vDur + ")" : "")));
  }

  var latest = post.latest_comment || post.latestComment || null;
  var latestNode = null;
  if (latest) {
    var lcAuthor = String(latest.author_name || latest.authorName || latest.dpn || "Người dùng");
    var lcText = String(latest.text || latest.comment || "");
    if (lcText) {
      latestNode = h("div", { class: "tl-latest-cmt" },
        h("strong", {}, lcAuthor + ": "),
        h("span", {}, lcText));
    }
  }

  return h("article", { class: "tl-card", "data-fid": fid },
    h("div", { class: "tl-card-head" },
      makeAvatar(authorAv, authorName, authorUid, "sm"),
      h("div", { class: "tl-author" },
        h("div", { class: "tl-author-name" }, authorName),
        timeLabel ? h("div", { class: "tl-author-time" }, timeLabel) : null),
      privacyLabel ? h("span", { class: "tl-privacy-badge" }, privacyLabel) : null),
    groupTitle ? h("div", { class: "tl-group-title" }, groupTitle) : null,
    contentNode,
    photosNode,
    linkNode,
    videoNode,
    h("div", { class: "tl-counts" }, likeCount + " lượt thích · " + commentCount + " bình luận"),
    latestNode,
    h("div", { class: "tl-actions" },
      h("button", {
        type: "button",
        class: "btn sm tl-react-btn" + (isLiked ? " primary" : ""),
        "aria-pressed": String(isLiked),
        onclick: function () { toggleReact(post); },
      }, isLiked ? "Bỏ thích" : "Thích"),
      h("button", {
        type: "button",
        class: "btn sm tl-comment-btn",
        onclick: function () { openPostModal(post); },
      }, "Mở bình luận"),
      h("button", {
        type: "button",
        class: "btn sm tl-likers-btn",
        onclick: function () { openPostModal(post, "likers_only"); },
      }, "Người đã thích"),
      isMine ? h("button", {
        type: "button",
        class: "btn sm tl-delete-btn",
        onclick: function () { deletePost(post); },
      }, "Xoá") : null));
}

function renderLoggedInView() {
  var st = state.status || {};
  var wrap = h("div", { class: "tl-wrap" });

  var identityBits = [];
  if (st.uid_masked) identityBits.push(String(st.uid_masked));
  else if (st.uid != null) identityBits.push("UID " + String(st.uid));
  if (st.phone_masked) identityBits.push(String(st.phone_masked));

  wrap.append(h("div", { class: "card wide tl-header" },
    makeAvatar(st.avatar_url || "", st.display_name || "Tôi", st.uid || "", "md"),
    h("div", { class: "tl-header-info" },
      h("div", { class: "tl-header-name" }, st.display_name || "Tài khoản điện thoại"),
      h("div", { class: "tl-header-meta" },
        identityBits.join(" · "),
        identityBits.length ? " " : null,
        h("span", { class: "tl-conn-badge " + (st.connected ? "ok" : "warn") }, st.connected ? "Đã kết nối" : "Chờ kết nối"))),
    h("div", { class: "tl-header-acts" },
      h("button", {
        id: "tl-refresh-btn",
        type: "button",
        class: "btn sm",
        onclick: function () { refresh(); },
      }, "Làm mới"),
      h("button", {
        id: "tl-logout-btn",
        type: "button",
        class: "btn sm",
        onclick: doMobileLogout,
      }, "Đăng xuất điện thoại"))));

  if (st.expired_reason) {
    wrap.append(h("p", { class: "notice bad", role: "alert" }, String(st.expired_reason)));
  }

  var notifStrip = h("div", { id: "tl-notif-strip", class: "card wide tl-notif-strip", role: "region", "aria-label": "Thông báo Tường nhà" });
  wrap.append(notifStrip);

  var fileInput = h("input", {
    id: "tl-compose-file",
    type: "file",
    accept: "image/jpeg,image/png,image/webp",
    onchange: function (e) {
      var f = e.target.files && e.target.files[0];
      state.selectedFile = f || null;
      draw();
    },
  });
  var privacySel = h("select", {
    id: "tl-compose-privacy",
    "aria-label": "Quyền riêng tư bài viết",
    onchange: function (e) { state.composePrivacy = e.target.value; },
  },
    h("option", { value: "only_me", selected: state.composePrivacy === "only_me" }, "Chỉ mình tôi (mặc định an toàn)"),
    h("option", { value: "friends", selected: state.composePrivacy === "friends" }, "Bạn bè Zalo"));
  privacySel.value = state.composePrivacy;

  var composeText = h("textarea", {
    id: "tl-compose-text",
    rows: "3",
    placeholder: "Bạn đang nghĩ gì?",
    oninput: function (e) { state.composeText = e.target.value; },
  });
  composeText.value = state.composeText;
  var composeSubmitBtn = h("button", {
    id: "tl-compose-submit",
    type: "submit",
    class: "btn sm primary",
  }, state.composeBusy ? "Đang đăng…" : "Đăng bài");
  composeSubmitBtn.disabled = Boolean(state.composeBusy);

  wrap.append(h("form", {
    class: "card wide tl-composer",
    onsubmit: function (e) {
      e.preventDefault();
      if (composeText && composeText.value !== undefined) state.composeText = composeText.value;
      if (privacySel && privacySel.value) state.composePrivacy = privacySel.value;
      submitPost();
    },
  },
    composeText,
    h("div", { class: "tl-compose-bar" },
      h("div", { class: "tl-compose-media" },
        fileInput,
        state.selectedFile ? h("span", { class: "inote" }, state.selectedFile.name || "Ảnh đã chọn") : null,
        state.selectedFile ? h("button", {
          type: "button",
          class: "btn sm",
          onclick: function () { state.selectedFile = null; draw(); },
        }, "Xoá ảnh") : null),
      h("div", { class: "tl-compose-right" },
        privacySel,
        composeSubmitBtn)),
    state.composeErr ? h("p", { class: "notice bad", style: "margin:.375rem 0 0" }, state.composeErr) : null));

  if (state.feedLoading && !state.posts.length) {
    wrap.append(h("div", { class: "card wide" }, h("p", { class: "inote" }, "Đang tải Tường nhà…")));
  } else if (state.feedErr && !state.posts.length) {
    wrap.append(h("div", { class: "card wide" },
      h("p", { class: "notice bad", style: "margin:0" }, state.feedErr),
      h("button", { type: "button", class: "btn sm", style: "margin-top:.5rem", onclick: function () { loadFeed(false); } }, "Thử lại")));
  } else if (!state.posts.length) {
    wrap.append(h("div", { class: "card wide" }, h("p", { class: "inote" }, "Chưa có bài viết nào trên Tường nhà.")));
  } else {
    if (state.feedErr) {
      wrap.append(h("p", { class: "notice bad" }, state.feedErr));
    }
    var feedBox = h("div", { class: "tl-feed" });
    for (var i = 0; i < state.posts.length; i++) {
      var card = renderPostCard(state.posts[i]);
      if (card) feedBox.append(card);
    }
    wrap.append(feedBox);
    if (state.nextCursor) {
      var loadMoreBtn = h("button", {
        id: "tl-load-more",
        type: "button",
        class: "btn",
        onclick: function () { loadFeed(true); },
      }, state.feedLoadingMore ? "Đang tải thêm…" : "Tải thêm");
      loadMoreBtn.disabled = Boolean(state.feedLoadingMore);
      wrap.append(h("div", { class: "tl-more-row" }, loadMoreBtn));
    }
  }

  return wrap;
}

function draw() {
  var page = document.getElementById("timeline-page");
  if (!page) return;
  if (!state.statusLoaded && state.statusLoading) {
    page.replaceChildren(h("div", { class: "tl-wrap" },
      h("div", { class: "card wide" }, h("p", { class: "inote" }, "Đang tải Tường nhà…"))));
    return;
  }
  if (!state.status || !state.status.logged_in) {
    page.replaceChildren(renderLoginView());
    return;
  }
  page.replaceChildren(renderLoggedInView());
  drawNotificationStrip();
}

function init(nextCtx) {
  if (nextCtx && typeof nextCtx === "object") {
    for (var k in nextCtx) {
      if (Object.prototype.hasOwnProperty.call(nextCtx, k) && nextCtx[k] !== undefined) {
        ctx[k] = nextCtx[k];
      }
    }
  }
  if (!visibilityBound && typeof document !== "undefined" && typeof document.addEventListener === "function") {
    document.addEventListener("visibilitychange", onVisibilityChange);
    visibilityBound = true;
  }
}

function render(force) {
  if (!state.statusLoaded || force) {
    return fetchStatus(Boolean(force));
  }
  updateSubHeader();
  draw();
  if ((!state.status || !state.status.logged_in)
    && state.loginStep === "secure_verification") {
    if (state.qrStatus === "waiting"
      && safeQrImageUrl(state.qrImage)
      && state.qrRemainSecs > 0
      && qrPollTimer === null) {
      startSecureQrPolling();
    } else if (state.qrStatus === ""
      && !state.qrLoading
      && !state.qrImage
      && safeExternalHttpsUrl(state.secureUrl)) {
      loadSecureQr(false);
    }
  }
  return Promise.resolve();
}

function refresh() {
  return fetchStatus(true);
}

function onSseNotification(payload) {
  var notif = (payload && payload.data && typeof payload.data === "object") ? payload.data : payload;
  if (!notif || typeof notif !== "object") return;
  var evAcct = (payload && payload.account != null)
    ? String(payload.account).trim()
    : ((notif && notif.account != null) ? String(notif.account).trim() : "");
  var expectedAcct = String(
    (ctx.S && (ctx.S.uid || ctx.S.mobileAccountUid))
    || (state.status && (state.status.account_uid || (state.status.uid != null ? state.status.uid : "")))
    || ""
  ).trim();
  if (evAcct && expectedAcct && evAcct !== expectedAcct) return;
  var nid = notif.id != null ? String(notif.id) : "";
  if (nid) {
    state.notifications = state.notifications.filter(function (x) { return String(x && x.id) !== nid; });
  }
  state.notifications.unshift(notif);
  if (state.notifications.length > 50) state.notifications.length = 50;
  drawNotificationStrip();
}

function reset() {
  stopSecurePolling();
  stateGen++;
  feedSeq++;
  closePostModal();
  state = makeInitialState();
  var page = document.getElementById("timeline-page");
  if (page) page.replaceChildren();
  updateSubHeader();
}

window.RaloTimeline = {
  init: init,
  setHooks: init,
  render: render,
  refresh: refresh,
  loadFeed: loadFeed,
  loadNotifications: loadNotifications,
  onSseNotification: onSseNotification,
  onLeave: stopSecurePolling,
  reset: reset,
  openPostModal: openPostModal,
  closePostModal: closePostModal,
  timelineImgUrl: timelineImgUrl,
  safeExternalHttpsUrl: safeExternalHttpsUrl,
  safeQrImageUrl: safeQrImageUrl,
  argbToCss: argbToCss,
  getState: function () { return state; },
};
})();
