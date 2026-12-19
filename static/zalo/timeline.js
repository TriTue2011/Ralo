/* Ralo — Tường nhà (Nhật ký điện thoại). Không cần bước build.
   Chữ từ người dùng/API luôn đi qua textContent / h(), tuyệt đối không innerHTML.
   Mọi ảnh ngoài đi qua proxy /api/timeline/image?url=... với referrerPolicy="no-referrer". */
function createRaloMobileView() {
"use strict";

var WARNING_TEXT = "Sẽ ĐĂNG XUẤT ứng dụng trên điện thoại VÀ phiên Web/PC của Ralo cùng tài khoản. Chỉ dùng tài khoản không cần dùng trên điện thoại.";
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

function viewElement(id) {
  return ctx.loginHost ? ctx.loginHost.querySelector("#" + id) : document.getElementById(id);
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
    deviceProfile: "", // "" = chưa chọn (không gửi, giữ danh tính thiết bị đã lưu) | "iphone" | "ipad"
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
    twoFaVerified: false,
    twoFaMethods: [],
    twoFaMethod: null,
    twoFaCode: "",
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
    composeExpanded: false,
    composePreview: "",
    composePrivacy: "only_me",
    composePrivacyIds: [],
    composePrivSource: "",
    composePrivOpen: false,
    composePrivPickerOpen: false,
    composePrivMode: "",
    composePrivDraft: [],
    composePrivQuery: "",
    composePrivManualUid: "",
    composePrivErr: "",
    contactsFriends: [],
    contactsGroups: [],
    contactsLoaded: false,
    contactsLoading: false,
    contactsErr: "",
    selectedPrivGroup: null,
    privGroupMembers: [],
    privGroupLoading: false,
    privGroupErr: "",
    composeLocation: null,
    composeLocOpen: false,
    composeLocQuery: "",
    composeLocPlaces: [],
    composeLocLoading: false,
    composeLocErr: "",
    composeLocCoords: null,
    composeLocDenied: false,
    typoPresets: [],
    composePreset: "",
    composeBgOpen: false,
    typoCatalog: [],
    reactionsConfig: [],
    reactionsSource: "",
    openReactBarFid: "",
    selectedFile: null,
    selectedAlbumFiles: [],
    selectedVideo: null,
    composeSticker: null,
    composeStickerOpen: false,
    stickerPacks: [],
    stickerItemsByPack: {},
    stickerPackId: 0,
    stickerLoading: false,
    stickerErr: "",
    stickerManualId: "",
    composeTags: [],
    composeTagOpen: false,
    friendsList: [],
    friendsSource: "",
    friendsLoading: false,
    tagQuery: "",
    tagManualUid: "",
    composeLinkUrl: "",
    composeLinkOpen: false,
    composeLinkPreview: null,
    composeLinkLoading: false,
    composeLinkErr: "",
    composeSong: null,
    composeMusicOpen: false,
    musicList: [],
    musicQuery: "",
    musicLoading: false,
    musicErr: "",
    musicManualId: "",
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
var privGroupSeq = 0;
var locReqSeq = 0;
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
  state.twoFaVerified = false;
  state.twoFaMethods = [];
  state.twoFaMethod = null;
  state.twoFaCode = "";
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

// Danh mục nền bài thật (cmd 1413, nhóm 12): mỗi mẫu có id, ảnh xem trước, ảnh nền, nhóm (cate_title), màu chữ, phông chữ.
// Mẫu chọn trong bộ soạn lưu dạng "c:<id>" để không lẫn với mẫu màu nhặt từ feed.
function ingressPrefix() {
  var raw = (typeof window !== "undefined" && typeof window.__zIng === "string") ? window.__zIng.trim() : "";
  if (!raw || raw.charAt(0) !== "/" || raw.charAt(1) === "/") return "";
  return raw.replace(/\/+$/, "");
}
function timelineCssUrl(path) {
  var p = /[?&](account|login_id)=/.test(path) ? path : withAcct(path);
  var ing = ingressPrefix();
  if (ing && p.charAt(0) === "/" && p.charAt(1) !== "/" && p.indexOf(ing + "/") !== 0) {
    return ing + p;
  }
  return p;
}
function typoFontUrl(raw) {
  if (typeof raw !== "string") return "";
  var s = raw.trim();
  if (!/^\/api\/timeline\/typo_font\/[0-9]+\/[0-9]+(?:\?[^\s"'\\<>(){};]*)?$/.test(s)) return "";
  return timelineCssUrl(s);
}
function typoFontFamily(item) {
  if (!item || item.id == null || !typoFontUrl(item.font_url)) return "";
  var idPart = String(item.id).replace(/[^0-9]/g, "");
  if (!idPart) return "";
  var verRaw = item.version;
  if (verRaw == null && typeof item.font_url === "string") {
    var m = item.font_url.trim().match(/^\/api\/timeline\/typo_font\/[0-9]+\/([0-9]+)(?:[?#]|$)/);
    if (m) verRaw = m[1];
  }
  var verPart = String(verRaw != null ? verRaw : 0).replace(/[^0-9]/g, "") || "0";
  return "ralo-typo-" + idPart + "-v" + verPart;
}
var TYPO_FONT_FALLBACK = 'Roboto,system-ui,-apple-system,"Segoe UI",sans-serif';
var loadedTypoFonts = Object.create(null);
var typoFontPromises = Object.create(null);
var typoFontReady = Object.create(null);
function typoFontKey(item) {
  var url = item ? typoFontUrl(item.font_url) : "";
  var fam = typoFontFamily(item);
  return (fam && url) ? (fam + "|" + url) : "";
}
function ensureTypoFont(item) {
  var url = item ? typoFontUrl(item.font_url) : "";
  var fam = typoFontFamily(item);
  if (!fam || !url) return "";
  var key = fam + "|" + url;
  if (typeof document === "undefined" || typeof document.createElement !== "function") return fam;
  var parent = document.head || document.body || document.documentElement;
  if (!parent) return fam;
  var styleEl = (typeof document.getElementById === "function" ? document.getElementById("ralo-typo-fonts") : null)
    || (parent.querySelector ? parent.querySelector("#ralo-typo-fonts") : null);
  if (!styleEl) {
    loadedTypoFonts = Object.create(null);
    typoFontPromises = Object.create(null);
    typoFontReady = Object.create(null);
    styleEl = document.createElement("style");
    if (typeof styleEl.setAttribute === "function") styleEl.setAttribute("id", "ralo-typo-fonts");
    else styleEl.id = "ralo-typo-fonts";
    if (typeof parent.appendChild === "function") parent.appendChild(styleEl);
    else if (typeof parent.append === "function") parent.append(styleEl);
    else return fam;
  }
  if (!loadedTypoFonts[key]) {
    var escUrl = String(url).replace(/["\\\n\r]/g, encodeURIComponent);
    var rule = '@font-face{font-family:"' + fam + '";src:url("' + escUrl + '");font-display:swap;}\n';
    styleEl.textContent = (styleEl.textContent || "") + rule;
    loadedTypoFonts[key] = true;
  }
  if (!typoFontPromises[key]) {
    if (document.fonts && typeof document.fonts.load === "function") {
      try {
        var loadP = document.fonts.load('1em "' + fam + '"', "Aa");
        if (loadP && typeof loadP.then === "function") {
          var markReady = function () { typoFontReady[key] = true; };
          typoFontPromises[key] = loadP.then(markReady, markReady);
        } else {
          typoFontReady[key] = true;
          typoFontPromises[key] = true;
        }
      } catch (e) {
        typoFontReady[key] = true;
        typoFontPromises[key] = true;
      }
    } else {
      typoFontReady[key] = true;
      typoFontPromises[key] = true;
    }
  }
  return fam;
}
function catalogIdOf(key) { key = String(key || ""); return key.indexOf("c:") === 0 ? key.slice(2) : ""; }
function catalogItem(id) {
  if (id === "" || id == null) return null;
  return state.typoCatalog.find(function (c) { return String(c.id) === String(id); }) || null;
}
function catalogImageCss(item, rawUrl) {
  var u = timelineImgUrl(rawUrl);
  if (!u) return "";
  var cssUrl = timelineCssUrl(u);
  var holder = argbToCss(item && item.bg_holder_color) || "#2b3440";
  return "background:" + holder + ' url("' + String(cssUrl).replace(/["\\\n\r]/g, encodeURIComponent) + '") center/cover no-repeat';
}
function catalogTileBgCss(item) {
  return catalogImageCss(item, item && item.preview);
}
function catalogBgCss(item) {
  return catalogImageCss(item, (item && (item.bg_url || item.preview)) || "");
}
function typoAlignCss(align) {
  var n = Number(align);
  return n === 0 ? "left" : n === 2 ? "right" : "center";
}
function catalogTypography(item, text) {
  var shortText = String(text || "").length <= 100;
  var s = Number(item && (shortText ? (item.max_size != null ? item.max_size : item.size) : (item.size != null ? item.size : item.max_size)));
  var lh = Number(item && (shortText ? (item.max_line_height != null ? item.max_line_height : item.line_height) : (item.line_height != null ? item.line_height : item.max_line_height)));
  return {
    fontSize: Number.isFinite(s) && s > 0 ? s : 0,
    lineHeight: Number.isFinite(lh) && lh > 0 ? lh : 0,
  };
}
function catalogStyle(item, text, fallbackInfo) {
  var parts = [];
  var bg = catalogBgCss(item);
  if (!bg && fallbackInfo) {
    var fbBg = argbToCss(fallbackInfo.bg_color);
    if (fbBg) bg = "background:" + fbBg;
  }
  if (bg) parts.push(bg);
  var fg = textColorCss(item && item.color) || textColorCss(fallbackInfo && fallbackInfo.text_color) || "#ffffff";
  parts.push("color:" + fg);
  var hint = textColorCss(item && item.color_hint);
  if (hint) {
    parts.push("--tn-typo-hint:" + hint);
    parts.push("--tn-typo-hint-op:1");
  }
  var rRaw = (item && item.ratio != null) ? item.ratio
    : (item && item.ratio_bg != null) ? item.ratio_bg
    : (fallbackInfo && fallbackInfo.ratio);
  var r = Number(rRaw);
  if (Number.isFinite(r) && r > 0) parts.push("aspect-ratio:" + r);
  var alignRaw = (item && item.align != null) ? item.align
    : (fallbackInfo && fallbackInfo.align != null ? fallbackInfo.align : 1);
  parts.push("text-align:" + typoAlignCss(alignRaw));
  parts.push("justify-items:" + (Number(alignRaw) === 0 ? "start" : Number(alignRaw) === 2 ? "end" : "center"));
  var fam = ensureTypoFont(item);
  if (fam) parts.push('font-family:"' + fam + '",' + TYPO_FONT_FALLBACK);
  var typo = catalogTypography(item, text);
  if (typo.fontSize > 0) parts.push("font-size:" + typo.fontSize + "px");
  if (typo.lineHeight > 0) parts.push("line-height:" + typo.lineHeight + "px");
  return parts.join(";");
}
function applyCatalogTypography(el, item, text) {
  if (!el || !el.style || !item) return;
  var typo = catalogTypography(item, text);
  el.style.fontSize = typo.fontSize > 0 ? typo.fontSize + "px" : "";
  el.style.lineHeight = typo.lineHeight > 0 ? typo.lineHeight + "px" : "";
  var baseSize = Number(item.size);
  if (String(text || "").length <= 100
    && typo.fontSize > 0
    && Number.isFinite(baseSize) && baseSize > 0
    && typo.fontSize > baseSize
    && Number(el.clientHeight) > 0
    && Number(el.scrollHeight) > Number(el.clientHeight) + 2) {
    el.style.fontSize = baseSize + "px";
    var baseLh = Number(item.line_height);
    if (Number.isFinite(baseLh) && baseLh > 0) {
      el.style.lineHeight = baseLh + "px";
    }
  }
}
function scheduleTypoMeasure(el, item, getText, isStillValid) {
  if (!el || !item) return;
  var key = typoFontKey(item);
  var run = function () {
    el._typoMeasureKey = "";
    if (typeof isStillValid === "function" && !isStillValid()) return;
    if (el.isConnected === false) return;
    var txt = typeof getText === "function" ? getText() : getText;
    applyCatalogTypography(el, item, txt);
  };
  if (key && !typoFontReady[key] && typoFontPromises[key] && typeof typoFontPromises[key].then === "function") {
    if (el._typoMeasureKey === key) return;
    el._typoMeasureKey = key;
    typoFontPromises[key].then(run, run);
    return;
  }
  if (typeof Promise === "function") Promise.resolve().then(run);
  else run();
}

function timelineImgUrl(raw) {
  var s = String(raw || "").trim();
  if (!s) return "";
  if (s.startsWith("/api/timeline/image?")) return withAcct(s);
  try {
    var u = new URL(s);
    if (u.protocol === "https:") {
      return withAcct("/api/timeline/image?url=" + encodeURIComponent(u.href));
    }
  } catch (e) { /* URL không hợp lệ */ }
  return "";
}

var ZALO_VIDEO_CDN_SUFFIXES = [
  "zadn.vn",
  "zdn.vn",
  "zaloapp.com",
  "zalo.me",
  "zing.vn",
  "zalocdn.com",
  "dlfl.vn",
  "dlmd.me",
];

function isZaloVideoCdnHost(host) {
  var h = String(host || "").replace(/\.+$/, "").toLowerCase();
  if (!h) return false;
  for (var i = 0; i < ZALO_VIDEO_CDN_SUFFIXES.length; i++) {
    var suf = ZALO_VIDEO_CDN_SUFFIXES[i];
    if (h === suf || h.endsWith("." + suf)) return true;
  }
  return false;
}

function timelineVideoUrl(raw) {
  var s = String(raw || "").trim();
  if (!s) return "";
  if (s.startsWith("/api/timeline/video?")) return withAcct(s);
  try {
    var u = new URL(s);
    if (u.protocol === "https:" && isZaloVideoCdnHost(u.hostname) && !/\.m3u8$/i.test(u.pathname || "")) {
      return withAcct("/api/timeline/video?url=" + encodeURIComponent(u.href));
    }
  } catch (e) { /* URL không hợp lệ */ }
  return safeExternalHttpsUrl(s);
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

// Màu CHỮ: Zalo gửi text_color=-1 (ARGB 0xFFFFFFFF) cho chữ trắng trên nền typofeed — argbToCss
// coi -1 là «không đặt» (đúng cho nền), nên chữ rơi về màu tối trên nền đậm (đo 13/12 bài 15714).
function textColorCss(val) {
  return Number(val) === -1 ? "#ffffff" : argbToCss(val);
}

// Biểu tượng nét đơn 24×24 của Ralo (không chép drawable của app Zalo). Môi trường không có SVG
// (DOM giả trong test) thì trả span rỗng.
var TN_ICONS = {
  image: '<rect x="3.5" y="4.5" width="17" height="15" rx="2.5"/><circle cx="9" cy="10" r="1.8"/><path d="m4 18 5-5 4 4 3-3 4 4"/>',
  video: '<rect x="2.5" y="6" width="13" height="12" rx="2.5"/><path d="M15.5 10.5 21.5 7v10l-6-3.5"/>',
  album: '<rect x="3.5" y="3.5" width="7" height="7" rx="1.5"/><rect x="13.5" y="3.5" width="7" height="7" rx="1.5"/><rect x="3.5" y="13.5" width="7" height="7" rx="1.5"/><rect x="13.5" y="13.5" width="7" height="7" rx="1.5"/>',
  memory: '<circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3 2"/>',
  pin: '<path d="M12 21s-6.5-5.6-6.5-11a6.5 6.5 0 0 1 13 0c0 5.4-6.5 11-6.5 11z"/><circle cx="12" cy="10" r="2.3"/>',
  tag: '<circle cx="9" cy="8" r="3.5"/><path d="M2.5 19.5c.8-3.4 3.4-5.2 6.5-5.2s5.7 1.8 6.5 5.2M18.5 8v6M15.5 11h6"/>',
  smile: '<circle cx="12" cy="12" r="8.5"/><path d="M8.5 14c.8 1.4 2 2.2 3.5 2.2s2.7-.8 3.5-2.2M9 9.5v.5M15 9.5v.5"/>',
  link: '<path d="M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1"/>',
  music: '<path d="M9 18V5.5l10-2V16"/><circle cx="6.5" cy="18" r="2.5"/><circle cx="16.5" cy="16" r="2.5"/>',
  typo: '<path d="M4 19 9.5 5h1L16 19M6 14.5h8M17.5 19v-6.5a2.5 2.5 0 0 1 5 0V19"/>',
  more: '<circle cx="5.5" cy="12" r="1.3"/><circle cx="12" cy="12" r="1.3"/><circle cx="18.5" cy="12" r="1.3"/>',
  heart: '<path d="M12 20.4s-7.5-4.7-9.2-9.2A5.2 5.2 0 0 1 12 6.6a5.2 5.2 0 0 1 9.2 4.6C19.5 15.7 12 20.4 12 20.4z"/>',
  comment: '<path d="M20.5 11.5a8 8 0 0 1-11.6 7.2L4 20l1.3-4.4a8 8 0 1 1 15.2-4.1z"/>',
  x: '<path d="M6 6l12 12M18 6 6 18"/>',
  lock: '<rect x="5" y="10.5" width="14" height="10" rx="2.5"/><path d="M8.5 10.5V8a3.5 3.5 0 0 1 7 0v2.5"/>',
  friends: '<circle cx="9" cy="8.5" r="3.3"/><path d="M3 19c.7-3.2 3.1-5 6-5s5.3 1.8 6 5M16 5.5a3 3 0 0 1 0 6M18 14.2c1.6.6 2.7 2.2 3 4.8"/>',
  down: '<path d="m7 10 5 5 5-5"/>',
  send: '<path d="M4 12 20 4l-6 16-3-7-7-1z"/>',
  speaker_off: '<path d="M4 9.5h3.5L12 5.5v13l-4.5-4H4z"/><path d="m16 9.5 5 5M21 9.5l-5 5"/>',
  speaker: '<path d="M4 9.5h3.5L12 5.5v13l-4.5-4H4z"/><path d="M15.5 9a4 4 0 0 1 0 6M18 6.5a7.5 7.5 0 0 1 0 11"/>',
};
function tnIcon(name, cls) {
  if (typeof document === "undefined" || typeof document.createElementNS !== "function") return h("span", { class: "tn-ic " + (cls || ""), "aria-hidden": "true" });
  var el = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  el.setAttribute("class", "tn-ic " + (cls || ""));
  el.setAttribute("viewBox", "0 0 24 24");
  el.setAttribute("aria-hidden", "true");
  // Dựng từng phần tử bằng createElementNS (timeline.js không gán innerHTML — quy tắc an toàn của dự án).
  var src = TN_ICONS[name] || "", re = /<(\w+)([^>]*)\/>/g, m;
  while ((m = re.exec(src))) {
    var child = document.createElementNS("http://www.w3.org/2000/svg", m[1]), ra = /([\w-]+)="([^"]*)"/g, am;
    while ((am = ra.exec(m[2]))) child.setAttribute(am[1], am[2]);
    el.appendChild(child);
  }
  return el;
}
// Nút có ở app Zalo nhưng Ralo chưa có gói đăng tương ứng (docs/TUONG-NHA-TUY-CHON-DANG-BAI.md): giữ đúng
// chỗ cho quen tay, bấm thì nói thẳng chưa hỗ trợ — không giả làm được.
function tnNotYet(label) {
  showToast(label + " chưa hỗ trợ trên Ralo (chưa có gói đăng loại này).", 3500);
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
  if (!post) return "Người dùng";
  return String(
    post.author_name || post.authorName
    || (post.author && (post.author.display_name || post.author.name))
    || "Người dùng"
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
  if (p === "some" || p === 2 || p === "2") return "Một số bạn bè";
  if (p === "except" || p === 3 || p === "3") return "Bạn bè ngoại trừ";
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
  var sub = viewElement("timeline-sub");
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
  var profileTag = state.status.device_profile === "ipad" ? " · iPad" : "";
  sub.textContent = name + " · " + conn + profileTag;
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
    try {
      const options = await ctx.api("/api/timeline/post_options");
      if (gen !== stateGen || currentUid() !== reqUid || seq !== feedSeq) return;
      state.typoPresets = options && Array.isArray(options.typo_presets) ? options.typo_presets : [];
      state.typoCatalog = options && Array.isArray(options.typo_catalog) ? options.typo_catalog : [];
      state.reactionsConfig = options && Array.isArray(options.reactions) ? options.reactions : [];
      state.reactionsSource = options && options.reactions_source ? String(options.reactions_source) : "";
    } catch (_) { /* Keep the feed usable if options cannot load. */ }
    if (gen !== stateGen || currentUid() !== reqUid || seq !== feedSeq) return;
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

function enterOtp(res) {
  stopSecurePolling();
  state.loginStep = "otp";
  state.otpInfo = res;
  state.otpCode = "";
  state.loginErr = res.error_message ? String(res.error_message) : "";
  draw();
}

// Captcha kéo trượt (Zalo mã 2060, 14/12): Ralo làm proxy trang zmcaptcha (gắn cookie phiên như app, LoginSecurityQuestionWebView)
// và giả lập cầu nối ZaloJavaScriptInterface.jsCall ⇒ trang trả captchaToken ⇒ đăng nhập lại kèm captcha_token như app.
var captchaWin = null;
function openCaptcha() {
  var url = "/api/mobile/captcha/view";
  try { captchaWin = window.open(url, "ralo-captcha", "width=420,height=640"); } catch (e) { captchaWin = null; }
  if (!captchaWin) {
    state.loginErr = "Trình duyệt chặn cửa sổ Captcha — cho phép cửa sổ bật lên rồi bấm Đăng nhập lại.";
    draw();
    return;
  }
  state.loginErr = "Máy chủ yêu cầu Captcha: kéo miếng ghép trong cửa sổ vừa mở, xong Ralo tự đăng nhập tiếp.";
  draw();
}
window.addEventListener("message", function (ev) {
  if (ev.origin !== location.origin || !ev.data || !ev.data.ralo_captcha) return;
  var r = ev.data.ralo_captcha;
  try { if (captchaWin && !captchaWin.closed) captchaWin.close(); } catch (e) { /* bỏ qua */ }
  captchaWin = null;
  if (r.ok && r.captcha_token) {
    submitLogin(String(r.captcha_token));
  } else {
    state.loginErr = "Captcha chưa đạt" + (r.error ? ": " + String(r.error) : "") + ". Bấm Đăng nhập để thử lại.";
    draw();
  }
});

async function submitLogin(captchaToken) {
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
    var res = await ctx.api("/api/mobile/login", "POST", Object.assign({ phone: phone, password: password, risk_ack: true },
      state.deviceProfile ? { device_profile: state.deviceProfile } : {},
      typeof captchaToken === "string" && captchaToken ? { captcha_token: captchaToken } : {}));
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
      if (ctx.onAuthenticated) { ctx.onAuthenticated(res); return; }
      await fetchStatus(true);
      return;
    }
    if (res.status === "otp_required") {
      enterOtp(res);
      return;
    }
    if (res.status === "secure_verification") {
      enterSecureVerification(res.secure_url);
      return;
    }
    if (res.status === "captcha_required" || res.error_code === 2060) {
      openCaptcha();
      return;
    }
    state.loginErr = String(res.error_message || res.error || "Đăng nhập thất bại.");
  } catch (e) {
    if (gen !== stateGen || currentUid() !== reqUid) return;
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
      state.loginErr = (res && (res.error_message || res.error)) ? String(res.error_message || res.error) : "Không gửi được yêu cầu OTP.";
    } else if (res.status === "secure_verification" || res.error_code === 2048 || res.secure_url) {
      state.otpInfo = res;
      enterSecureVerification(res.secure_url);
      return;
    } else {
      state.otpInfo = res;
      if (res.error_message) state.loginErr = String(res.error_message);
      else if (res.sent === true) showToast(res.delivery_message || "Đã gửi yêu cầu OTP");
      else state.loginErr = String(res.delivery_message || "Chưa gửi được mã OTP.");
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
      if (ctx.onAuthenticated) { ctx.onAuthenticated(res); return; }
      await fetchStatus(true);
      return;
    }
    if (res.status === "secure_verification") {
      enterSecureVerification(res.secure_url);
      return;
    }
    state.loginErr = String(res.error_message || res.error || "Mã OTP không đúng hoặc đã hết hạn.");
  } catch (e) {
    if (gen !== stateGen || currentUid() !== reqUid) return;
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
    if (legacySecureHost()) loadSecureQr(false);
    loadTwoFaMethods();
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
      state.seqErr = String(res.error_message || "Hãy sử dụng mã kích hoạt để tiếp tục đăng nhập");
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
      state.seqErr = String(res.error_message || "Hãy sử dụng mã kích hoạt để tiếp tục đăng nhập");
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

function legacySecureHost() {
  return /^https:\/\/accounts\.zalo\.me(?::443)?(?:[/?#]|$)/i.test(state.secureUrl);
}

async function loadTwoFaMethods() {
  return twoFaRequest("methods", null);
}

async function twoFaRequest(action, method) {
  if (state.secureOtpBusy || state.loginBusy || typeof ctx.api !== "function") return;
  let gen = stateGen, reqUid = currentUid(), reqUrl = state.secureUrl;
  state.secureOtpBusy = true;
  state.secureOtpErr = "";
  if (action === "select") { state.twoFaVerified = false; state.twoFaMethod = null; state.twoFaCode = ""; }
  draw();
  try {
    let payload = { method: method };
    if (action === "verify") payload.code = state.twoFaCode;
    let res = await ctx.api("/api/mobile/secure/2fa/" + action, action === "methods" ? "GET" : "POST", action === "methods" ? undefined : payload);
    if (gen !== stateGen || reqUid !== currentUid() || reqUrl !== state.secureUrl || state.loginStep !== "secure_verification") return;
    if (!res || res.error || res.error_message) throw new Error(res && (res.error_message || res.error) || "Không nhận được phản hồi 2FA");
    if (action === "methods") state.twoFaMethods = Array.isArray(res.methods) ? res.methods : [];
    if (action === "select" && res.selected) state.twoFaMethod = method;
    if (action === "verify" && res.verified) {
      state.twoFaVerified = true;
      state.twoFaCode = "";
      state.secureOtpBusy = false;
      await completeSecureOnce();
      return;
    }
  } catch (e) {
    if (gen !== stateGen || reqUid !== currentUid() || reqUrl !== state.secureUrl || state.loginStep !== "secure_verification") return;
    state.secureOtpErr = String(e && e.message || "Lỗi xác minh 2FA");
  }
  state.secureOtpBusy = false;
  draw();
}

async function loadSecureQr(forceNew) {
  if (!legacySecureHost()) return;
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
    var cdEl = viewElement("tl-qr-countdown");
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
    var res = await ctx.api("/api/mobile/secure/complete", "POST", { phone: phone, password: password, risk_ack: true });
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
      if (ctx.onAuthenticated) { ctx.onAuthenticated(res); return; }
      await fetchStatus(true);
      return;
    }
    if (res.status === "otp_required") { enterOtp(res); return; }
    if (res.status === "secure_verification" || res.error_code === 2048 || res.secure_url) {
      state.secureUrl = String(res.secure_url || state.secureUrl || "");
      state.loginErr = String(res.error_message || res.error || "Thiết bị chưa được duyệt xong. Hãy hoàn tất trên trang xác minh rồi bấm lại.");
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
      showToast("Không đăng xuất được: " + window.RaloErrors.text(res.error), 5000);
      return;
    }
    stopSecurePolling();
    revokeVideoPreviewUrl(state.selectedVideo);
    stateGen++;
    feedSeq++;
    var keepRisk = false;
    var prevProfile = (state.status && state.status.device_profile) || null;
    state = makeInitialState();
    state.riskAck = keepRisk;
    state.status = { logged_in: false, connected: false, device_profile: prevProfile };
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

function revokeVideoPreviewUrl(videoObj) {
  if (videoObj && videoObj.previewUrl && typeof URL !== "undefined" && typeof URL.revokeObjectURL === "function") {
    try { URL.revokeObjectURL(videoObj.previewUrl); } catch (_) {}
  }
}

function clearMediaConflicts(keep) {
  if (keep !== "photo") {
    state.selectedFile = null;
    state.composePreview = "";
  }
  if (keep !== "album") {
    state.selectedAlbumFiles = [];
  }
  if (keep !== "video") {
    revokeVideoPreviewUrl(state.selectedVideo);
    state.selectedVideo = null;
  }
  if (keep !== "sticker") {
    state.composeSticker = null;
    if (keep === "link") state.composeStickerOpen = false;
  }
  if (keep !== "link") {
    state.composeLinkPreview = null;
    state.composeLinkUrl = "";
    state.composeLinkOpen = false;
    state.composeLinkErr = "";
  }
  if (keep !== "typo") {
    state.composePreset = "";
    state.composeBgOpen = false;
  }
  if (keep === "video" || keep === "sticker" || keep === "link" || keep === "typo") {
    state.composeSong = null;
    state.composeMusicOpen = false;
  }
}

function songPayload(song) {
  return song && song.id ? { id: String(song.id), enable_lyric: Boolean(song.enable_lyric) } : null;
}

function foldViText(s) {
  return String(s || "")
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "")
    .replace(/[đĐ]/g, "d")
    .toLowerCase();
}

function stripMemVersion(raw) {
  var s = raw != null ? String(raw).trim() : "";
  if (!s) return "";
  return s.replace(/_[0-9]+$/, "");
}

function normalizePrivacyIds(rawList) {
  var seen = {};
  var out = [];
  var arr = Array.isArray(rawList) ? rawList : [];
  for (var i = 0; i < arr.length; i++) {
    var item = arr[i];
    var s = (item && typeof item === "object") ? item.uid : item;
    s = s != null ? String(s).trim() : "";
    if (!s || seen[s]) continue;
    seen[s] = true;
    if (/^[1-9][0-9]*$/.test(s)) {
      var n = Number(s);
      if (Number.isSafeInteger(n) && n > 0 && n <= 2147483647) out.push(n);
      else out.push(s);
    } else {
      out.push(s);
    }
  }
  return out;
}

function availableTagFriends() {
  var selfUid = String((state.status && state.status.uid != null ? state.status.uid : "") || currentUid() || "");
  var byUid = {};
  var out = [];
  function pushPerson(uidVal, nameVal, avtVal) {
    var u = uidVal != null ? String(uidVal).trim() : "";
    if (!u || u === selfUid || u === "100617995" || byUid[u]) return;
    byUid[u] = true;
    out.push({
      uid: u,
      name: String(nameVal || ("UID " + u)),
      avt: String(avtVal || ""),
    });
  }
  (Array.isArray(state.friendsList) ? state.friendsList : []).forEach(function (f) {
    if (!f) return;
    pushPerson(f.uid != null ? f.uid : f.id, f.display_name || f.dpn || f.name, f.avatar_url || f.avt || f.avatar);
  });
  (Array.isArray(state.posts) ? state.posts : []).forEach(function (p) {
    if (!p) return;
    pushPerson(postAuthorUid(p), postAuthorName(p), postAuthorAvatar(p));
    if (Array.isArray(p.tags)) {
      p.tags.forEach(function (t) {
        if (!t) return;
        pushPerson(t.uid != null ? t.uid : t.id, t.name || t.dpn || t.display_name, t.avt || t.avatar_url || t.avatar);
      });
    }
  });
  return out;
}

function availablePrivacyFriends(mode) {
  var selfUid = String((state.status && state.status.uid != null ? state.status.uid : "") || currentUid() || "");
  var byUid = {};
  var out = [];
  function pushPerson(uidVal, nameVal, avtVal) {
    var u = uidVal != null ? String(uidVal).trim() : "";
    if (!u || u === selfUid || u === "100617995" || byUid[u]) return;
    byUid[u] = true;
    out.push({
      uid: u,
      name: String(nameVal || ("UID " + u)),
      avt: String(avtVal || ""),
    });
  }
  function pushList(list) {
    (Array.isArray(list) ? list : []).forEach(function (f) {
      if (!f) return;
      pushPerson(
        f.uid != null ? f.uid : (f.id != null ? f.id : f.userId),
        f.display_name || f.dpn || f.name || f.zaloName,
        f.avatar_url || f.avt || f.avatar
      );
    });
  }
  var ctxFriends = (ctx.S && Array.isArray(ctx.S.friends)) ? ctx.S.friends : [];
  if (mode === "some_contacts") {
    pushList(state.contactsFriends);
    pushList(ctxFriends);
    pushList(availableTagFriends());
  } else {
    pushList(availableTagFriends());
    pushList(state.contactsFriends);
    pushList(ctxFriends);
  }
  return out;
}

function availablePrivacyGroups() {
  var byId = {};
  var out = [];
  function pushList(list) {
    (Array.isArray(list) ? list : []).forEach(function (g) {
      if (!g) return;
      var gid = g.id != null ? g.id : (g.group_id != null ? g.group_id : g.groupId);
      var gidStr = gid != null ? String(gid).trim() : "";
      if (!gidStr || byId[gidStr]) return;
      byId[gidStr] = true;
      var mc = g.member_count != null ? g.member_count
        : (g.totalMember != null ? g.totalMember : (g.memberCount != null ? g.memberCount : null));
      out.push({
        id: gidStr,
        name: String(g.name || g.title || ("Nhóm " + gidStr)),
        member_count: mc != null && Number.isFinite(Number(mc)) ? Number(mc) : null,
      });
    });
  }
  pushList(state.contactsGroups);
  pushList(ctx.S && ctx.S.groups);
  return out;
}

function resetContactsCache() {
  state.contactsFriends = [];
  state.contactsGroups = [];
  state.contactsLoaded = false;
  state.contactsLoading = false;
  state.contactsErr = "";
  state.selectedPrivGroup = null;
  state.privGroupMembers = [];
  state.privGroupLoading = false;
  state.privGroupErr = "";
}

async function loadContactsForPrivacy() {
  if (state.contactsLoading || typeof ctx.api !== "function") return;
  var reqUid = currentUid();
  var gen = stateGen;
  state.contactsLoading = true;
  state.contactsErr = "";
  draw();
  try {
    var res = await ctx.api("/api/contacts");
    if (gen !== stateGen || currentUid() !== reqUid) return;
    state.contactsLoading = false;
    if (!res || res.error) {
      state.contactsErr = (res && res.error) ? String(res.error) : "Không tải được danh bạ.";
      draw();
      return;
    }
    var rawFriends = (res.friends && Array.isArray(res.friends.rows)) ? res.friends.rows
      : (Array.isArray(res.friends) ? res.friends : []);
    var rawGroups = (res.groups && Array.isArray(res.groups.rows)) ? res.groups.rows
      : (Array.isArray(res.groups) ? res.groups : []);
    state.contactsFriends = rawFriends.map(function (f) {
      if (!f) return null;
      var uid = f.uid != null ? f.uid : (f.id != null ? f.id : f.userId);
      var uidStr = uid != null ? String(uid).trim() : "";
      if (!uidStr) return null;
      return {
        uid: uidStr,
        name: String(f.display_name || f.dpn || f.name || f.zaloName || ("UID " + uidStr)),
        avt: String(f.avatar_url || f.avt || f.avatar || ""),
      };
    }).filter(Boolean);
    state.contactsGroups = rawGroups.map(function (g) {
      if (!g) return null;
      var gid = g.id != null ? g.id : (g.group_id != null ? g.group_id : g.groupId);
      var gidStr = gid != null ? String(gid).trim() : "";
      if (!gidStr) return null;
      var mc = g.member_count != null ? g.member_count
        : (g.totalMember != null ? g.totalMember : (g.memberCount != null ? g.memberCount : null));
      return {
        id: gidStr,
        name: String(g.name || g.title || ("Nhóm " + gidStr)),
        member_count: mc != null && Number.isFinite(Number(mc)) ? Number(mc) : null,
      };
    }).filter(Boolean);
    state.contactsLoaded = true;
    state.contactsErr = "";
  } catch (e) {
    if (gen !== stateGen || currentUid() !== reqUid) return;
    state.contactsLoading = false;
    state.contactsErr = (e && e.message) ? String(e.message) : "Lỗi tải danh bạ.";
  }
  draw();
}

async function loadGroupMembersForPrivacy(group) {
  if (!group || !group.id || typeof ctx.api !== "function") return;
  var reqUid = currentUid();
  var gen = stateGen;
  var seq = ++privGroupSeq;
  var gid = String(group.id);
  state.selectedPrivGroup = group;
  state.privGroupMembers = [];
  state.privGroupLoading = true;
  state.privGroupErr = "";
  state.composePrivDraft = [];
  state.composePrivErr = "";
  draw();
  try {
    var res = await ctx.api("/api/svc/get_group_info", "POST", { group_id: gid });
    if (gen !== stateGen || currentUid() !== reqUid || seq !== privGroupSeq || !state.selectedPrivGroup || String(state.selectedPrivGroup.id) !== gid) return;
    state.privGroupLoading = false;
    if (!res || res.error) {
      state.privGroupErr = (res && res.error) ? String(res.error) : "Không tải được thành viên nhóm.";
      draw();
      return;
    }
    var gMap = (res.data && res.data.gridInfoMap) || res.gridInfoMap || null;
    var gInfo = (gMap && gMap[gid]) || null;
    var rawIds = [];
    if (gInfo && Array.isArray(gInfo.memVerList)) rawIds = gInfo.memVerList;
    else if (gInfo && Array.isArray(gInfo.memberIds)) rawIds = gInfo.memberIds;
    else if (res.data && Array.isArray(res.data.members)) rawIds = res.data.members;
    else if (Array.isArray(res.members)) rawIds = res.members;
    else if (Array.isArray(res.memberIds)) rawIds = res.memberIds;
    else if (Array.isArray(res.memVerList)) rawIds = res.memVerList;

    var memInfoRaw = (res.data && res.data.memInfo) || res.memInfo || {};
    var memInfoMap = {};
    if (Array.isArray(memInfoRaw)) {
      memInfoRaw.forEach(function (mi) {
        if (!mi) return;
        var mid = stripMemVersion(mi.uid != null ? mi.uid : mi.id);
        if (mid) memInfoMap[mid] = mi.display_name || mi.dpn || mi.name || mi.zaloName || "";
      });
    } else if (memInfoRaw && typeof memInfoRaw === "object") {
      Object.keys(memInfoRaw).forEach(function (k) {
        var mi = memInfoRaw[k];
        var mid = stripMemVersion(k);
        if (!mid) return;
        if (mi && typeof mi === "object") {
          memInfoMap[mid] = mi.display_name || mi.dpn || mi.name || mi.zaloName || "";
        } else if (typeof mi === "string") {
          memInfoMap[mid] = mi;
        }
      });
    }

    var selfUid = String((state.status && state.status.uid != null ? state.status.uid : "") || currentUid() || "");
    var friendMap = {};
    function addVerifiedFriend(f) {
      if (!f) return;
      var fuidRaw = f.uid != null ? f.uid : (f.id != null ? f.id : f.userId);
      var fuid = fuidRaw != null ? String(fuidRaw).trim() : "";
      if (!fuid || fuid === selfUid || fuid === "100617995" || friendMap[fuid]) return;
      friendMap[fuid] = {
        uid: fuid,
        name: String(f.display_name || f.dpn || f.name || f.zaloName || ("UID " + fuid)),
        avt: String(f.avatar_url || f.avt || f.avatar || ""),
      };
    }
    (Array.isArray(state.friendsList) ? state.friendsList : []).forEach(addVerifiedFriend);
    (Array.isArray(state.contactsFriends) ? state.contactsFriends : []).forEach(addVerifiedFriend);
    ((ctx.S && Array.isArray(ctx.S.friends)) ? ctx.S.friends : []).forEach(addVerifiedFriend);

    var seen = {};
    var members = [];
    for (var i = 0; i < rawIds.length; i++) {
      var item = rawIds[i];
      var uidRaw = (item && typeof item === "object")
        ? (item.uid != null ? item.uid : (item.id != null ? item.id : item.memberId))
        : item;
      var uid = stripMemVersion(uidRaw);
      if (!uid || !/^[1-9][0-9]*$/.test(uid) || uid === selfUid || uid === "100617995" || seen[uid]) continue;
      seen[uid] = true;
      var fMatch = friendMap[uid];
      var itemName = (item && typeof item === "object") ? (item.display_name || item.dpn || item.name || item.zaloName || "") : "";
      var infoName = memInfoMap[uid] || "";
      var name = (fMatch && fMatch.name) || itemName || infoName || ("UID " + uid);
      var avt = (fMatch && fMatch.avt) || ((item && typeof item === "object") ? String(item.avatar_url || item.avt || item.avatar || "") : "");
      members.push({
        uid: uid,
        name: String(name),
        avt: String(avt),
        isFriend: Boolean(fMatch),
      });
    }
    state.privGroupMembers = members;
    var matchingFriends = members.filter(function (m) { return m.isFriend; });
    state.composePrivDraft = matchingFriends.slice(0, 100).map(function (m) {
      return { uid: m.uid, name: m.name };
    });
    if (matchingFriends.length > 100) {
      state.composePrivErr = "Nhóm có hơn 100 bạn bè, đã chọn 100 người đầu tiên.";
    }
  } catch (e) {
    if (gen !== stateGen || currentUid() !== reqUid || seq !== privGroupSeq || !state.selectedPrivGroup || String(state.selectedPrivGroup.id) !== gid) return;
    state.privGroupLoading = false;
    state.privGroupErr = (e && e.message) ? String(e.message) : "Lỗi tải thành viên nhóm.";
  }
  draw();
}

async function fetchNearbyPlaces(opts) {
  if (typeof ctx.api !== "function") return;
  var o = opts || {};
  var reqUid = currentUid();
  var gen = stateGen;
  var seq = ++locReqSeq;
  state.composeLocLoading = true;
  state.composeLocErr = "";
  draw();
  try {
    var params = [];
    if (o.lat != null && Number.isFinite(Number(o.lat))) params.push("lat=" + encodeURIComponent(String(o.lat)));
    if (o.lng != null && Number.isFinite(Number(o.lng))) params.push("lng=" + encodeURIComponent(String(o.lng)));
    var q = String(o.q || "").trim();
    if (q) params.push("q=" + encodeURIComponent(q));
    var url = "/api/timeline/places" + (params.length ? "?" + params.join("&") : "");
    var res = await ctx.api(url);
    if (gen !== stateGen || currentUid() !== reqUid || seq !== locReqSeq) return;
    state.composeLocLoading = false;
    if (!res || res.error) {
      state.composeLocErr = (res && res.error) ? String(res.error) : "Không tải được danh sách địa điểm.";
      draw();
      return;
    }
    if (Array.isArray(res.places)) {
      state.composeLocPlaces = res.places;
    }
    if (res.needs_location && res.message && !state.composeLocCoords) {
      state.composeLocErr = String(res.message);
    }
  } catch (e) {
    if (gen !== stateGen || currentUid() !== reqUid || seq !== locReqSeq) return;
    state.composeLocLoading = false;
    state.composeLocErr = "Không tải được danh sách địa điểm.";
  }
  draw();
}

function requestDevicePlaces() {
  if (typeof navigator === "undefined" || !navigator.geolocation || typeof navigator.geolocation.getCurrentPosition !== "function") {
    state.composeLocDenied = true;
    state.composeLocErr = "Cho phép truy cập vị trí để hiện địa điểm gần đây";
    state.composeLocLoading = false;
    draw();
    return;
  }
  var reqUid = currentUid();
  var gen = stateGen;
  var seq = ++locReqSeq;
  state.composeLocLoading = true;
  state.composeLocErr = "";
  draw();
  navigator.geolocation.getCurrentPosition(function (pos) {
    if (gen !== stateGen || currentUid() !== reqUid || seq !== locReqSeq || !state.composeLocOpen) return;
    var lat = pos && pos.coords ? pos.coords.latitude : null;
    var lng = pos && pos.coords ? pos.coords.longitude : null;
    if (lat == null || lng == null || !Number.isFinite(Number(lat)) || !Number.isFinite(Number(lng))) {
      state.composeLocDenied = true;
      state.composeLocLoading = false;
      state.composeLocErr = "Cho phép truy cập vị trí để hiện địa điểm gần đây";
      draw();
      return;
    }
    state.composeLocCoords = { latitude: Number(lat), longitude: Number(lng) };
    state.composeLocDenied = false;
    fetchNearbyPlaces({ lat: Number(lat), lng: Number(lng), q: state.composeLocQuery });
  }, function () {
    if (gen !== stateGen || currentUid() !== reqUid || seq !== locReqSeq || !state.composeLocOpen) return;
    state.composeLocDenied = true;
    state.composeLocLoading = false;
    state.composeLocErr = "Cho phép truy cập vị trí để hiện địa điểm gần đây";
    draw();
  }, { timeout: 15000 });
}

function clearMusicConflicts() {
  state.composePreset = "";
  state.composeBgOpen = false;
  if (state.selectedVideo || state.composeSticker || state.composeLinkPreview || state.composeLinkUrl) {
    revokeVideoPreviewUrl(state.selectedVideo);
    state.selectedVideo = null;
    state.composeSticker = null;
    state.composeLinkPreview = null;
    state.composeLinkUrl = "";
    state.composeLinkErr = "";
  }
}

function resetComposeState() {
  revokeVideoPreviewUrl(state.selectedVideo);
  state.composeText = "";
  state.composePreset = "";
  state.composeBgOpen = false;
  state.composeExpanded = false;
  state.composePreview = "";
  state.selectedFile = null;
  state.selectedAlbumFiles = [];
  state.selectedVideo = null;
  state.composeSticker = null;
  state.composeStickerOpen = false;
  state.stickerManualId = "";
  state.stickerErr = "";
  state.composeTags = [];
  state.composeTagOpen = false;
  state.tagQuery = "";
  state.tagManualUid = "";
  state.composeLinkUrl = "";
  state.composeLinkOpen = false;
  state.composeLinkPreview = null;
  state.composeLinkLoading = false;
  state.composeLinkErr = "";
  state.composeSong = null;
  state.composeMusicOpen = false;
  state.musicQuery = "";
  state.musicErr = "";
  state.musicManualId = "";
  state.composePrivacy = "only_me";
  state.composePrivacyIds = [];
  state.composePrivSource = "";
  state.composePrivOpen = false;
  state.composePrivPickerOpen = false;
  state.composePrivMode = "";
  state.composePrivDraft = [];
  state.composePrivQuery = "";
  state.composePrivManualUid = "";
  state.composePrivErr = "";
  state.selectedPrivGroup = null;
  state.privGroupMembers = [];
  state.privGroupLoading = false;
  state.privGroupErr = "";
  state.composeLocation = null;
  state.composeLocOpen = false;
  state.composeLocQuery = "";
  state.composeLocPlaces = [];
  state.composeLocLoading = false;
  state.composeLocErr = "";
  state.composeLocCoords = null;
  state.composeLocDenied = false;
  state.composeErr = "";
}

function tagUidArray() {
  return (Array.isArray(state.composeTags) ? state.composeTags : [])
    .map(function (t) { return Number(t && t.uid); })
    .filter(function (n) { return Number.isFinite(n) && n > 0; });
}

function canSubmitPost() {
  return Boolean(
    String(state.composeText || "").trim()
    || state.selectedFile
    || (Array.isArray(state.selectedAlbumFiles) && state.selectedAlbumFiles.length > 0)
    || state.selectedVideo
    || state.composeSticker
    || state.composeLinkPreview
    || String(state.composeLinkUrl || "").trim()
  );
}

async function submitPost() {
  if (state.composeBusy) return;
  var text = String(state.composeText || "");
  var privacy = (state.composePrivacy === "friends" || state.composePrivacy === "some" || state.composePrivacy === "except" || state.composePrivacy === "only_me")
    ? state.composePrivacy
    : "only_me";
  var privIds = (privacy === "some" || privacy === "except") ? normalizePrivacyIds(state.composePrivacyIds) : [];
  if ((privacy === "some" || privacy === "except") && !privIds.length) {
    state.composeErr = "Vui lòng chọn ít nhất 1 bạn bè cho quyền xem này.";
    draw();
    return;
  }
  if ((privacy === "some" || privacy === "except") && privIds.length > 100) {
    state.composeErr = "Chỉ được chọn tối đa 100 bạn bè.";
    draw();
    return;
  }
  var albumFiles = Array.isArray(state.selectedAlbumFiles) ? state.selectedAlbumFiles : [];
  var file = state.selectedFile;
  var video = state.selectedVideo;
  var sticker = state.composeSticker;
  var rawLinkUrl = String(state.composeLinkUrl || "").trim();
  var linkUrl = (state.composeLinkPreview && state.composeLinkPreview.url)
    ? safeExternalHttpsUrl(state.composeLinkPreview.url)
    : safeExternalHttpsUrl(rawLinkUrl);
  var hasPhotoOrAlbum = Boolean(file || albumFiles.length > 0);
  if (!video && !hasPhotoOrAlbum && !sticker && !linkUrl) {
    if (rawLinkUrl) {
      state.composeErr = "Vui lòng nhập liên kết HTTPS hợp lệ.";
      draw();
      return;
    }
    if (state.composeSong) {
      state.composeErr = "Nhạc chỉ đính kèm được với Ảnh hoặc Album.";
      draw();
      return;
    }
    if (!text.trim()) {
      state.composeErr = "Vui lòng nhập nội dung hoặc chọn ảnh để đăng.";
      draw();
      return;
    }
  }
  var tagUids = tagUidArray();
  var songObj = songPayload(state.composeSong);
  var reqUid = currentUid();
  var gen = stateGen;
  state.composeBusy = true;
  state.composeErr = "";
  draw();
  try {
    var res;
    if (video) {
      var vForm = new FormData();
      vForm.append("type", "video");
      vForm.append("video", video.file, video.name || "video.mp4");
      vForm.append("width", String(video.width || 720));
      vForm.append("height", String(video.height || 1280));
      vForm.append("caption", text);
      vForm.append("privacy", privacy);
      if (privIds.length) vForm.append("privacy_ids", JSON.stringify(privIds));
      if (tagUids.length) vForm.append("tags", JSON.stringify(tagUids));
      if (state.composeLocation) vForm.append("location", JSON.stringify(state.composeLocation));
      res = await ctx.apiForm("/api/timeline/post", vForm);
    } else if (albumFiles.length >= 2) {
      var aForm = new FormData();
      aForm.append("type", "album");
      for (var ai = 0; ai < albumFiles.length; ai++) {
        var af = albumFiles[ai].file;
        aForm.append("file_" + ai, af, (af && af.name) || ("photo_" + ai + ".jpg"));
      }
      aForm.append("caption", text);
      aForm.append("privacy", privacy);
      if (privIds.length) aForm.append("privacy_ids", JSON.stringify(privIds));
      if (tagUids.length) aForm.append("tags", JSON.stringify(tagUids));
      if (state.composeLocation) aForm.append("location", JSON.stringify(state.composeLocation));
      if (songObj) aForm.append("song", JSON.stringify(songObj));
      res = await ctx.apiForm("/api/timeline/post", aForm);
    } else if (albumFiles.length === 1 || file) {
      var pFile = albumFiles.length === 1 ? albumFiles[0].file : file;
      var form = new FormData();
      form.append("file", pFile, (pFile && pFile.name) || "photo.jpg");
      form.append("caption", text);
      form.append("privacy", privacy);
      if (privIds.length) form.append("privacy_ids", JSON.stringify(privIds));
      if (tagUids.length) form.append("tags", JSON.stringify(tagUids));
      if (state.composeLocation) form.append("location", JSON.stringify(state.composeLocation));
      if (songObj) form.append("song", JSON.stringify(songObj));
      res = await ctx.apiForm("/api/timeline/post", form);
    } else if (sticker) {
      var sPayload = { type: "sticker", sticker_id: Number(sticker.id), text: text, privacy: privacy };
      if (privIds.length) sPayload.privacy_ids = privIds;
      if (tagUids.length) sPayload.tags = tagUids;
      if (state.composeLocation) sPayload.location = state.composeLocation;
      res = await ctx.api("/api/timeline/post", "POST", sPayload);
    } else if (linkUrl) {
      var lPayload = { type: "link", link_url: linkUrl, text: text, privacy: privacy };
      if (privIds.length) lPayload.privacy_ids = privIds;
      if (tagUids.length) lPayload.tags = tagUids;
      if (state.composeLocation) lPayload.location = state.composeLocation;
      res = await ctx.api("/api/timeline/post", "POST", lPayload);
    } else {
      var payload = { text: text, privacy: privacy };
      var catSel = catalogItem(catalogIdOf(state.composePreset));
      if (catSel) payload.typofeed_id = Number(catSel.id);
      else if (state.composePreset) payload.typo_preset = state.composePreset;
      if (privIds.length) payload.privacy_ids = privIds;
      if (tagUids.length) payload.tags = tagUids;
      if (state.composeLocation) payload.location = state.composeLocation;
      res = await ctx.api("/api/timeline/post", "POST", payload);
    }
    if (gen !== stateGen || currentUid() !== reqUid) return;
    state.composeBusy = false;
    if (!res || res.error) {
      state.composeErr = (res && res.error) ? String(res.error) : "Không đăng được bài viết.";
      draw();
      return;
    }
    resetComposeState();
    showToast("Đã đăng lên Tường nhà");
    await loadFeed(false);
  } catch (e) {
    if (gen !== stateGen || currentUid() !== reqUid) return;
    state.composeBusy = false;
    state.composeErr = (e && e.message) ? String(e.message) : "Lỗi mạng khi đăng bài.";
    draw();
  }
}

async function loadStickerPacks() {
  if (typeof ctx.api !== "function" || state.stickerLoading) return;
  var reqUid = currentUid();
  var gen = stateGen;
  state.stickerLoading = true;
  state.stickerErr = "";
  draw();
  try {
    var res = await ctx.api("/api/timeline/stickers");
    if (gen !== stateGen || currentUid() !== reqUid) return;
    state.stickerLoading = false;
    if (!res || res.error) {
      state.stickerErr = (res && res.error) ? String(res.error) : "Không tải được bộ sticker.";
      draw();
      return;
    }
    var packs = Array.isArray(res.packs) ? res.packs
      : (Array.isArray(res.categories) ? res.categories
      : (Array.isArray(res.cates) ? res.cates
      : (Array.isArray(res) ? res : [])));
    state.stickerPacks = packs;
    if (packs.length && !state.stickerPackId) {
      var firstId = Number(packs[0].id != null ? packs[0].id : packs[0].cate_id) || 0;
      if (firstId) {
        state.stickerPackId = firstId;
        draw();
        await loadStickerPackItems(firstId);
        return;
      }
    }
  } catch (e) {
    if (gen !== stateGen || currentUid() !== reqUid) return;
    state.stickerLoading = false;
    state.stickerErr = (e && e.message) ? String(e.message) : "Lỗi tải sticker.";
  }
  draw();
}

async function loadStickerPackItems(packId) {
  var pid = Number(packId) || 0;
  if (!pid || typeof ctx.api !== "function") return;
  if (state.stickerItemsByPack[pid]) { draw(); return; }
  var reqUid = currentUid();
  var gen = stateGen;
  state.stickerLoading = true;
  state.stickerErr = "";
  draw();
  try {
    var res = await ctx.api("/api/timeline/stickers/" + encodeURIComponent(String(pid)));
    if (gen !== stateGen || currentUid() !== reqUid) return;
    state.stickerLoading = false;
    if (!res || res.error) {
      state.stickerErr = (res && res.error) ? String(res.error) : "Không tải được danh sách sticker.";
    } else {
      state.stickerItemsByPack[pid] = Array.isArray(res.stickers) ? res.stickers
        : (Array.isArray(res.items) ? res.items : (Array.isArray(res) ? res : []));
    }
  } catch (e) {
    if (gen !== stateGen || currentUid() !== reqUid) return;
    state.stickerLoading = false;
    state.stickerErr = (e && e.message) ? String(e.message) : "Lỗi tải sticker.";
  }
  draw();
}

async function loadFriends() {
  if (typeof ctx.api !== "function" || state.friendsLoading) return;
  var reqUid = currentUid();
  var gen = stateGen;
  state.friendsLoading = true;
  draw();
  try {
    var res = await ctx.api("/api/timeline/friends");
    if (gen !== stateGen || currentUid() !== reqUid) return;
    state.friendsLoading = false;
    if (res && !res.error) {
      state.friendsList = Array.isArray(res.friends) ? res.friends
        : (Array.isArray(res.users) ? res.users
        : (Array.isArray(res.list) ? res.list : (Array.isArray(res) ? res : [])));
      state.friendsSource = String(res.source || "");
    }
  } catch (_) {
    if (gen !== stateGen || currentUid() !== reqUid) return;
    state.friendsLoading = false;
  }
  draw();
}

async function fetchLinkPreview() {
  var safeUrl = safeExternalHttpsUrl(state.composeLinkUrl);
  if (!safeUrl) {
    state.composeLinkErr = "Vui lòng nhập liên kết HTTPS hợp lệ.";
    draw();
    return;
  }
  if (typeof ctx.api !== "function" || state.composeLinkLoading) return;
  var reqUid = currentUid();
  var gen = stateGen;
  state.composeLinkLoading = true;
  state.composeLinkErr = "";
  draw();
  try {
    var res = await ctx.api("/api/timeline/link_preview", "POST", { url: safeUrl });
    if (gen !== stateGen || currentUid() !== reqUid) return;
    state.composeLinkLoading = false;
    if (!res || res.error) {
      state.composeLinkErr = (res && res.error) ? String(res.error) : "Không xem trước được liên kết.";
      draw();
      return;
    }
    var prev = (res.preview && typeof res.preview === "object") ? res.preview : res;
    var previewUrl = safeExternalHttpsUrl(prev.url) || safeUrl;
    clearMediaConflicts("link");
    state.composeLinkUrl = previewUrl;
    state.composeLinkPreview = Object.assign({}, prev, { url: previewUrl });
    state.composeLinkErr = "";
    state.composeExpanded = true;
  } catch (e) {
    if (gen !== stateGen || currentUid() !== reqUid) return;
    state.composeLinkLoading = false;
    state.composeLinkErr = (e && e.message) ? String(e.message) : "Lỗi tải xem trước liên kết.";
  }
  draw();
}

async function loadMusicList(query) {
  if (typeof ctx.api !== "function" || state.musicLoading) return;
  var q = String(query || "").trim();
  var reqUid = currentUid();
  var gen = stateGen;
  state.musicLoading = true;
  state.musicErr = "";
  draw();
  try {
    var url = q
      ? "/api/timeline/music/search?q=" + encodeURIComponent(q)
      : "/api/timeline/music";
    var res = await ctx.api(url);
    if (gen !== stateGen || currentUid() !== reqUid) return;
    state.musicLoading = false;
    if (!res || res.error) {
      state.musicErr = (res && res.error) ? String(res.error) : "Không tải được danh sách nhạc.";
    } else {
      state.musicList = Array.isArray(res.songs) ? res.songs
        : (Array.isArray(res.music) ? res.music
        : (Array.isArray(res.items) ? res.items : (Array.isArray(res) ? res : [])));
    }
  } catch (e) {
    if (gen !== stateGen || currentUid() !== reqUid) return;
    state.musicLoading = false;
    state.musicErr = (e && e.message) ? String(e.message) : "Lỗi tải nhạc.";
  }
  draw();
}

function updateTopReactions(post, prevId, newId) {
  var raw = Array.isArray(post.top_reactions) ? post.top_reactions : [];
  var map = {};
  var order = [];
  for (var i = 0; i < raw.length; i++) {
    var item = raw[i];
    if (!item || Number(item.id) <= 0) continue;
    var id = Number(item.id);
    if (!map[id]) {
      map[id] = { id: id, count: Number(item.count) || 0 };
      order.push(id);
    } else {
      map[id].count += Number(item.count) || 0;
    }
  }
  if (prevId > 0 && prevId !== newId && map[prevId]) {
    map[prevId].count = Math.max(0, map[prevId].count - 1);
  }
  if (newId > 0 && prevId !== newId) {
    if (map[newId]) map[newId].count += 1;
    else {
      map[newId] = { id: newId, count: 1 };
      order.push(newId);
    }
  }
  var next = order
    .map(function (id) { return map[id]; })
    .filter(function (it) { return it.count > 0; })
    .sort(function (a, b) { return b.count - a.count; });
  post.top_reactions = next;
}

async function selectReact(post, newId, reactContext) {
  var fid = postIdOf(post);
  if (!fid || typeof ctx.api !== "function") return;
  var reqUid = currentUid();
  var gen = stateGen;
  var prevId = postCurrentReactionId(post);
  var targetId = Number(newId) > 0 ? Number(newId) : 0;
  var ctxCode = reactContext != null ? Number(reactContext) : 0;
  try {
    var res = await ctx.api("/api/timeline/post/" + encodeURIComponent(fid) + "/react", "POST", {
      new_reaction_id: targetId,
      current_reaction_id: prevId,
      react_context: ctxCode,
    });
    if (gen !== stateGen || currentUid() !== reqUid) return;
    if (!res || res.error) {
      showToast("Không cập nhật được cảm xúc: " + ((res && res.error) || "lỗi phản hồi"), 4000);
      return;
    }
    var curCount = Number(post.like_count != null ? post.like_count : (post.likeCount || 0));
    var delta = prevId <= 0 && targetId > 0 ? 1 : (prevId > 0 && targetId <= 0 ? -1 : 0);
    var nextCount = typeof res.like_count === "number"
      ? res.like_count
      : Math.max(0, curCount + delta);
    post.current_reaction_id = targetId;
    post.currentReactionId = targetId;
    post.is_liked = targetId > 0;
    post.isLiked = targetId > 0;
    post.like_count = nextCount;
    post.likeCount = nextCount;
    if (Array.isArray(res.top_reactions)) {
      post.top_reactions = res.top_reactions;
    } else {
      updateTopReactions(post, prevId, targetId);
    }
    state.openReactBarFid = "";
    draw();
    if (state.activePost && postIdOf(state.activePost) === fid) {
      if (state.activePost !== post) {
        state.activePost.current_reaction_id = post.current_reaction_id;
        state.activePost.currentReactionId = post.currentReactionId;
        state.activePost.is_liked = post.is_liked;
        state.activePost.isLiked = post.isLiked;
        state.activePost.like_count = post.like_count;
        state.activePost.likeCount = post.likeCount;
        state.activePost.top_reactions = post.top_reactions;
      }
      loadPostLikers(fid);
    }
  } catch (e) {
    if (gen !== stateGen || currentUid() !== reqUid) return;
    showToast("Lỗi cảm xúc: " + ((e && e.message) || "lỗi mạng"), 4000);
  }
}

async function toggleReact(post) {
  var curId = postCurrentReactionId(post);
  var defaultItem = reactionList().find(function (r) { return r && r.enable_post !== false; });
  var nextId = curId > 0 ? 0 : (defaultItem ? Number(defaultItem.id) : 1);
  return selectReact(post, nextId, 0);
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

function timelineListError(res) {
  var message = String(res.error || res.message || "Lỗi tải dữ liệu");
  // Only explicit permission responses qualify; unknown server/session/network errors stay visible.
  if (/session|phiên|dang_nhap/i.test(message)) return message + (res.code != null ? " (" + res.code + ")" : "");
  if (/permission|forbidden|access.denied|not.allowed|only.owner|không có quyền|chỉ (người đăng|chủ)|bạn chung/i.test(message) || Number(res.code) === 403) return "";
  return message + (res.code != null ? " (" + res.code + ")" : "");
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
      state.commentsErr = (res && res.error) ? timelineListError(res) : "Không tải được bình luận.";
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
    state.commentsErr = (e && e.message) ? timelineListError(e) : "Lỗi tải bình luận.";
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
      state.likersErr = (res && res.error) ? timelineListError(res) : "Không tải được lượt thích.";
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
    state.likersErr = (e && e.message) ? timelineListError(e) : "Lỗi tải lượt thích.";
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
  // Bảng bình luận/cảm xúc mở từ màn xem ảnh: đóng bảng thì quay về ảnh, giữ màn xem ảnh.
  if (!state.commentsSheet) closeMediaViewer();
  state.commentsSheet = false;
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
  var old = viewElement("tl-modal");
  if (old && typeof old.remove === "function") old.remove();
}

function openPostModal(post, focusSection) {
  var fid = postIdOf(post);
  if (!fid) return;
  modalGen++;
  state.activePost = post;
  state.reactionsOnly = focusSection === "likers_only";
  state.commentsSheet = focusSection === "comments_sheet" || (focusSection === "likers_only" && Boolean(mediaViewerCleanup));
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
  loadPostComments(fid, false);
}

async function openPostByFid(fid) {
  var idStr = fid != null ? String(fid) : "";
  if (!idStr) return;
  modalGen++;
  var mGen = modalGen;
  var placeholder = { fid: idStr };
  state.reactionsOnly = false;
  state.commentsSheet = false;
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
  var dlg = viewElement("tl-modal");
  if (dlg) return dlg;
  dlg = h("div", {
    id: "tl-modal",
    class: "fwd-dlg tl-modal tn-sheet",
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

function isStrangerAggregate(u) { return Boolean(u) && String(u.uid) === "100617995"; }

function renderModalBody() {
  var dlg = viewElement("tl-modal");
  if (!dlg || !state.activePost) return;
  var post = state.activePost;
  var fid = postIdOf(post);
  var total = Math.max(Number(post.like_count || post.likeCount || 0), state.likers.length);
  // Máy chủ tự gửi dòng gộp «N người khác» bằng tài khoản hệ thống «người lạ» (app Android lm20.c:
  // uid "100617995"). Có dòng đó thì không tự cộng thêm, và dòng đó không có nút nhắn tin.
  var hasAggregate = state.likers.some(isStrangerAggregate);
  var hidden = hasAggregate ? 0 : Math.max(0, total - state.likers.length);
  var likersNode = h("div", { class: "tl-likers-list" },
    h("p", { class: "inote" }, "Bạn chỉ xem được cảm xúc của bạn bè"),
    state.likersLoading ? h("p", { class: "inote" }, "Đang tải lượt thích…") : null,
    state.likersErr ? h("p", { class: "notice bad" }, window.RaloErrors.text(state.likersErr)) : null,
    state.likers.map(function (u) {
      var name = String(u.display_name || u.dpn || u.name || "Người dùng");
      var uReactId = Number(u.reaction_id != null ? u.reaction_id : (u.reactionId != null ? u.reactionId : 1));
      var uReactEmoji = uReactId > 0 ? reactionEmojiOf(reactionMeta(uReactId)) : "❤";
      return h("div", { class: "tn-reactor" },
        makeAvatar(u.avatar_url || u.avt || u.avatar || "", name, u.uid, "sm"),
        h("div", {}, h("strong", {}, name), h("div", { class: "tn-reactor-heart" }, uReactEmoji)),
        isStrangerAggregate(u) ? null : h("button", { type: "button", "aria-label": "Nhắn tin cho " + name, disabled: !u.uid || !ctx.openTimelineChat,
          onclick: function () { closePostModal(); ctx.openTimelineChat(u); } }, "💬"));
    }),
    hidden && !state.likersLoading ? h("div", { class: "tn-reactor" }, h("span", { class: "tn-unknown" }, "?"), h("span", {}, hidden + " người khác")) : null);
  if (state.reactionsOnly) {
    dlg.className = "tl-modal tn-sheet tn-reactions-sheet";
    dlg.replaceChildren(h("div", { class: "tl-modal-box" },
      h("div", { class: "tl-modal-head" }, h("button", { type: "button", onclick: function () { state.reactionsOnly = false; renderModalBody(); }, "aria-label": "Quay lại" }, "←"),
        h("strong", {}, total + " người bày tỏ cảm xúc"), h("button", { type: "button", onclick: closePostModal, "aria-label": "Đóng" }, "×")), likersNode));
    return;
  }
  dlg.className = "tl-modal tn-sheet tn-detail-page";

  var commentsNode;
  if (state.commentsLoading && !state.comments.length) {
    commentsNode = h("p", { class: "inote" }, "Đang tải bình luận…");
  } else if (!state.comments.length && Number(post.comment_count || post.commentCount || 0) > 0) {
    commentsNode = null;
  } else if (!state.comments.length) {
    commentsNode = h("div", { class: "tn-comments-empty" }, h("span", { "aria-hidden": "true" }, "💬"), h("strong", {}, "Tham gia bình luận hoạt động này"), h("p", {}, "Chưa có bình luận nào. Hãy chia sẻ cảm nghĩ của bạn."));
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
    oninput: function (e) { state.commentInput = e.target.value; var btn = viewElement("tl-comment-submit"); if (btn) btn.disabled = Boolean(state.commentBusy || !state.commentInput.trim()); },
  });
  commentIn.value = state.commentInput;
  var commentSubmitBtn = h("button", {
    id: "tl-comment-submit",
    type: "submit",
    class: "btn sm primary",
  }, state.commentBusy ? "Đang gửi…" : "Gửi");
  commentSubmitBtn.disabled = Boolean(state.commentBusy || !state.commentInput.trim());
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

  // Bảng bình luận mở từ màn xem ảnh (như app): đè lên ảnh, dòng ai đã thả tim, danh sách/«Chưa có
  // bình luận nào», ô «Nhập bình luận» và tự đặt con trỏ để bàn phím bật lên.
  if (state.commentsSheet) {
    var liked = Boolean(post.is_liked || post.isLiked);
    var others = Math.max(0, total - (liked ? 1 : 0));
    var who = liked ? (others ? "Bạn và " + others + " người khác" : "Bạn") : (total ? total + " người" : "");
    commentIn.setAttribute("placeholder", "Nhập bình luận");
    var sheetEmpty = !state.comments.length && !state.commentsLoading && !(Number(post.comment_count || post.commentCount || 0) > 0)
      ? h("div", { class: "tn-cs-empty" }, h("div", { class: "tn-cs-art", "aria-hidden": "true" }, tnIcon("comment")),
          h("strong", {}, "Chưa có bình luận nào"), h("p", {}, "Hãy là người đầu tiên bình luận bài đăng này."))
      : null;
    dlg.className = "tl-modal tn-sheet tn-comments-sheet";
    dlg.replaceChildren(h("div", { class: "tl-modal-box" },
      h("div", { class: "tn-cs-handle", onclick: closePostModal, "aria-hidden": "true" }),
      who ? h("button", { type: "button", class: "tn-cs-who", onclick: function () { state.reactionsOnly = true; renderModalBody(); } },
        h("span", { class: "tn-heart-dot" }, "❤"), " " + who) : null,
      h("div", { class: "tl-modal-scroll" },
        Number(post.comment_count || post.commentCount || 0) > 0 ? h("p", { class: "inote" }, "Có " + Number(post.comment_count || post.commentCount) + " bình luận. Bạn chỉ xem được bình luận của bạn bè.") : null,
        state.commentsErr ? h("p", { class: "notice bad" }, window.RaloErrors.text(state.commentsErr)) : null,
        sheetEmpty || commentsNode, commentsMoreBtn),
      h("form", { class: "tl-comment-form tn-cs-form", onsubmit: function (e) {
        e.preventDefault();
        if (commentIn && commentIn.value !== undefined) state.commentInput = commentIn.value;
        submitComment();
      } },
        h("button", { type: "button", class: "tn-cs-ic", "aria-label": "Sticker", onclick: function () { tnNotYet("Bình luận bằng sticker"); } }, tnIcon("smile")),
        commentIn,
        h("button", { type: "button", class: "tn-cs-ic", "aria-label": "Ảnh", onclick: function () { tnNotYet("Bình luận bằng ảnh"); } }, tnIcon("image")),
        commentSubmitBtn)));
    commentSubmitBtn.className = "tn-cs-send";
    commentSubmitBtn.replaceChildren(tnIcon("send"));
    commentSubmitBtn.setAttribute("aria-label", "Gửi bình luận");
    if (!state.commentInput && typeof commentIn.focus === "function") setTimeout(function () { commentIn.focus(); }, 50);
    return;
  }

  var modalTitle = "Bình luận";
  var postNode;
  if (state.activePostLoading) {
    postNode = h("div", { class: "tl-modal-post" },
      h("p", { class: "inote" }, "Đang tải chi tiết bài viết…"));
  } else if (state.activePostErr) {
    postNode = h("div", { class: "tl-modal-post" },
      h("p", { class: "notice bad" }, window.RaloErrors.text(state.activePostErr)));
  } else {
    postNode = h("div", { class: "tl-modal-post" }, renderPostCard(post, true));
  }

  var box = h("div", { class: "fwd-box tl-modal-box" },
    h("div", { class: "tl-modal-head" },
      h("div", { class: "tl-modal-title" }, modalTitle),
      h("button", {
        id: "tl-modal-close",
        type: "button",
        class: "btn sm",
        onclick: closePostModal,
      }, "←")),
    h("div", { class: "tl-modal-scroll" },
      postNode,

      h("div", { class: "tl-modal-sec", id: "tl-modal-comments" },
        h("h4", {}, "Bình luận"),
        Number(post.comment_count || post.commentCount || 0) > 0 ? h("p", { class: "inote" }, "Có " + Number(post.comment_count || post.commentCount) + " bình luận. Bạn chỉ xem được bình luận của bạn bè.") : null,
        state.commentsErr ? h("p", { class: "notice bad" }, window.RaloErrors.text(state.commentsErr)) : null,
        commentsNode,
        commentsMoreBtn)),
    commentForm);

  dlg.replaceChildren(box);
}

function drawNotificationStrip() {
  var strip = viewElement("tl-notif-strip");
  if (!strip) return;
  strip.hidden = !state.notifications.length;
  if (!state.notifications.length) { strip.replaceChildren(); return; }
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
      h("p", { class: "notice bad", style: "margin:0" }, window.RaloErrors.text(state.statusErr)),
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


    var qrStatusNode = null;
    if (state.qrStatus === "scanned") {
      var friendMsg = state.qrFriendName
        ? (state.qrFriendName + " đã xác nhận, đang đăng nhập…")
        : "Bạn bè đã xác nhận, đang đăng nhập…";
      qrStatusNode = h("p", { id: "tl-qr-status", class: "notice" }, friendMsg);
    } else if (state.qrStatus === "rejected") {
      qrStatusNode = h("p", { id: "tl-qr-status", class: "notice bad", role: "alert" }, window.RaloErrors.text(state.qrErr) || "Bạn bè đã từ chối yêu cầu xác minh.");
    } else if (state.qrStatus === "expired") {
      qrStatusNode = h("p", { id: "tl-qr-status", class: "notice bad", role: "alert" }, window.RaloErrors.text(state.qrErr) || "Mã QR đã hết hạn.");
    } else if (state.qrStatus === "error" || state.qrErr) {
      qrStatusNode = h("p", { id: "tl-qr-status", class: "notice bad", role: "alert" }, window.RaloErrors.text(state.qrErr) || "Không tải được mã QR xác minh.");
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
      h("h3", {}, "Xác minh bảo mật"),
      legacySecureHost() ? h("div", { class: "tl-secure-section" },
        h("h4", {}, "1. Chọn 3 người bạn trò chuyện gần đây nhất"),
        h("div", { class: "tl-login-acts" }, seqLoadBtn),
        seqChoicesNode,
        state.seqErr ? h("p", { id: "tl-seq-err", class: "notice bad", role: "alert" }, window.RaloErrors.text(state.seqErr)) : null) : null,
      h("div", { class: "tl-secure-section" },
        h("h4", {}, "2. Nhận mã xác minh"),
        h("button", { type: "button", disabled: state.secureOtpBusy, onclick: loadTwoFaMethods }, "Tải lại cách nhận mã"),
        h("div", { class: "tl-otp-methods" }, state.twoFaMethods.map(function (m) {
          const button = h("button", { type: "button", "data-secure-otp-method": String(m.method),
            onclick: function () { twoFaRequest("select", m.method); } }, m.label);
          button.disabled = state.secureOtpBusy || state.loginBusy;
          return button;
        })),
        state.twoFaMethod !== null ? h("div", {},
          state.twoFaMethods.some(function (m) { return m.method === state.twoFaMethod && m.id === "btn_manual_otp"; })
            ? h("p", { class: "inote" }, "Làm theo hướng dẫn từ tổng đài (gọi tổng đài hỗ trợ hoặc nhắn tin theo cú pháp hiển thị trên điện thoại) để nhận mã.") : null,
          h("input", { id: "tl-2fa-code", type: "text", inputmode: "numeric", autocomplete: "one-time-code", value: state.twoFaCode,
            oninput: function (e) { state.twoFaCode = e.target.value; } }),
          h("button", { id: "tl-2fa-verify", type: "button", disabled: state.secureOtpBusy || state.loginBusy,
            onclick: function () { twoFaRequest("verify", state.twoFaMethod); } }, "Xác minh mã")) : null,
        state.secureOtpErr ? h("p", { id: "tl-secure-otp-err", class: "notice bad", role: "alert" }, window.RaloErrors.text(state.secureOtpErr)) : null),
      legacySecureHost() ? h("div", { class: "tl-secure-section" },
        h("h4", {}, "3. Nhờ bạn bè quét mã QR"),
        h("p", { class: "inote" }, "Nhờ một người bạn quét mã QR này bằng app điện thoại (mở app điện thoại → biểu tượng quét QR. Không quét bằng camera điện thoại, không tự quét bằng chính tài khoản đang đăng nhập)."),
        h("ol", { class: "tl-qr-conds" },
          h("li", {}, "Đã là bạn bè trên 15 ngày"),
          h("li", {}, "Không bị khoá tài khoản do vi phạm trong 15 ngày"),
          h("li", {}, "Không hỗ trợ người khác đăng nhập trong 15 ngày")),
        h("div", { class: "tl-qr-box" },
          state.qrLoading ? h("p", { class: "inote" }, "Đang tải mã QR xác minh…") : null,
          (!state.qrLoading && safeQrImg)
            ? h("img", {
                id: "tl-secure-qr-img",
                class: "tl-qr-img",
                src: safeQrImg,
                alt: "Mã QR xác minh",
                referrerpolicy: "no-referrer",
              })
            : null,
          (state.qrStatus === "waiting" && state.qrRemainSecs > 0)
            ? h("p", { id: "tl-qr-countdown", class: "inote" }, "Hết hạn sau " + state.qrRemainSecs + " giây")
            : null,
          qrStatusNode,
          qrRefreshBtn)) : null,
      state.loginErr ? h("p", { id: "tl-login-err", class: "notice bad", role: "alert" }, window.RaloErrors.text(state.loginErr)) : null,
      h("div", { class: "tl-login-acts" },
        (legacySecureHost() || state.twoFaVerified) ? completeBtn : null,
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
        state.loginErr ? h("p", { class: "notice bad", id: "tl-login-err", role: "alert" }, window.RaloErrors.text(state.loginErr)) : null,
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
      var btn = viewElement("tl-login-submit");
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
    placeholder: "Mật khẩu tài khoản",
    oninput: function (e) { state.password = e.target.value; },
  });
  passIn.value = state.password;
  var profileBox = renderDeviceProfileChoice();
  var loginSubmitBtn = h("button", {
    id: "tl-login-submit",
    type: "submit",
    class: "btn primary",
  }, state.loginBusy ? "Đang đăng nhập…" : "Đăng nhập điện thoại");
  loginSubmitBtn.disabled = !state.riskAck || state.loginBusy;

  wrap.append(h("div", { class: "card wide tl-login-card" },
    h("h3", {}, ctx.loginHost ? "Đăng nhập tài khoản Điện thoại" : "Đăng nhập tài khoản điện thoại cho Tường nhà"),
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
      profileBox,
      h("div", { class: "field" },
        h("label", { for: "tl-phone" }, "Số điện thoại"),
        phoneIn),
      h("div", { class: "field" },
        h("label", { for: "tl-password" }, "Mật khẩu"),
        passIn),
      state.loginErr ? h("p", { class: "notice bad", id: "tl-login-err", role: "alert" }, window.RaloErrors.text(state.loginErr)) : null,
      h("div", { class: "tl-login-acts" },
        loginSubmitBtn))));
  return wrap;
}

var DEVICE_PROFILE_NOTES = {
  iphone: "Mặc định: máy chủ chỉ cho 1 điện thoại đăng nhập cùng lúc — đăng nhập này sẽ đăng xuất ứng dụng trên điện thoại thật của bạn, và đăng nhập lại trên điện thoại thật sẽ đá phiên này.",
  ipad: "Khai báo hồ sơ phần cứng iPad (iPad16,3, dev_type=tablet) trên cùng luồng mật khẩu/OTP iOS để thử giữ điện thoại thật. LƯU Ý: chưa được kiểm chứng với máy chủ thật (chưa thấy luồng QR iPad riêng trong mã nguồn), nên máy chủ vẫn có thể đá điện thoại thật, đòi xác minh thêm hoặc đá máy tính bảng khác — hãy thử bằng tài khoản thử trước.",
};

function currentDeviceProfile() {
  if (state.deviceProfile === "ipad" || state.deviceProfile === "iphone") return state.deviceProfile;
  return state.status && state.status.device_profile === "ipad" ? "ipad" : "iphone";
}

function renderDeviceProfileChoice() {
  var cur = currentDeviceProfile();
  var note = h("p", { class: "inote", id: "tl-profile-note" }, DEVICE_PROFILE_NOTES[cur]);
  function option(value, label) {
    var input = h("input", {
      type: "radio",
      name: "tl-device-profile",
      id: "tl-profile-" + value,
      value: value,
      onchange: function (e) {
        if (!e.target.checked) return;
        state.deviceProfile = value;
        note.textContent = DEVICE_PROFILE_NOTES[value];
      },
    });
    input.checked = cur === value;
    return h("label", { class: "tl-profile-opt", for: "tl-profile-" + value }, input, h("span", {}, label));
  }
  return h("fieldset", { class: "field tl-device-profile", id: "tl-device-profile" },
    h("legend", {}, "Đăng nhập với tư cách"),
    option("iphone", "Điện thoại chính"),
    option("ipad", "Máy tính bảng — giữ điện thoại thật"),
    note);
}

// Both views use the existing HTTPS-only photo normalizer.
function renderPhotoGrid(post, detail) {
  var raw = [post.photos, post.media, post.images].find(Array.isArray) || [];
  if (post.ftype === 23 && Array.isArray(post.items)) raw = post.items.filter(function (i) { return i && i.content && (i.content.origin || i.content.thumb); }).map(function (i) { return Object.assign({}, i.content, { layout: i.layout }); });
  var photos = raw.filter(Boolean).map(function (p) { return { url: timelineImgUrl(typeof p === "string" ? p : (p.origin || p.url || p.thumb || p.thumb_url || p.thumbUrl || p.src)), layout: p.layout }; }).filter(function (p) { return p.url; });
  if (!photos.length) return null;
  var layouts = photos.map(function (p) { return p.layout; });
  var mosaic = detail && photos.length > 1 && layouts.every(function (l) { return l && [l.left,l.top,l.right,l.bottom].every(Number.isFinite) && l.right > l.left && l.bottom > l.top && l.left >= 0 && l.top >= 0; });
  var maxX = mosaic ? Math.max.apply(null, layouts.map(function (l) { return l.right; })) : 1;
  var maxY = mosaic ? Math.max.apply(null, layouts.map(function (l) { return l.bottom; })) : 1;
  var visible = mosaic || detail ? photos : photos.slice(0, 4);
  return h("div", { class: "tl-photo-grid tn-photos tn-photos-" + Math.min(photos.length, 4) + (detail ? " tn-photos-detail" : "") + (mosaic ? " tn-mosaic" : ""), style: mosaic ? "aspect-ratio:" + maxX + "/" + maxY : "" },
    visible.map(function (p, index) {
      var l = p.layout;
      var style = mosaic ? "left:" + l.left/maxX*100 + "%;top:" + l.top/maxY*100 + "%;width:" + (l.right-l.left)/maxX*100 + "%;height:" + (l.bottom-l.top)/maxY*100 + "%;" : "";
      return h("button", { type: "button", class: "tn-photo-tile", style: style,
        "aria-label": "Xem ảnh " + (index + 1), onclick: function () { openMediaViewer(post, photos, index); } },
        h("img", { class: "tl-photo", src: p.url, alt: "Ảnh " + (index+1), loading: "lazy", referrerpolicy: "no-referrer" }),
        !mosaic && !detail && index === 3 && photos.length > 4 ? h("span", { class: "tn-photo-more" }, "+" + (photos.length-4)) : null);
    }));
}

var EFFECT_TEXT_EMOJI = {
  "/-heart": "❤️",
  ":b": "😍",
  ":>": "🤣",
  ":o": "😮",
  ":-((": "😭",
  ":-(": "😭",
  ":-h": "😡",
};

function reactionEmojiOf(item) {
  if (!item) return "❤️";
  var et = String(item.effect_text || "").trim();
  return EFFECT_TEXT_EMOJI[et] || "❤️";
}

function reactionList() {
  return state && Array.isArray(state.reactionsConfig) && state.reactionsConfig.length ? state.reactionsConfig : [];
}

function reactionMeta(id) {
  var num = Number(id);
  var list = reactionList();
  for (var i = 0; i < list.length; i++) {
    if (Number(list[i] && list[i].id) === num) return list[i];
  }
  if (num > 0) {
    return { id: num, name_vi: num === 1 ? "Thích" : "Cảm xúc", effect_text: num === 1 ? "/-heart" : "" };
  }
  return null;
}

function postCurrentReactionId(post) {
  if (!post) return 0;
  if (post.current_reaction_id != null && Number(post.current_reaction_id) > 0) return Number(post.current_reaction_id);
  if (post.currentReactionId != null && Number(post.currentReactionId) > 0) return Number(post.currentReactionId);
  return (post.is_liked || post.isLiked) ? 1 : 0;
}

function buildLikeBtnKids(curId) {
  if (curId > 0) {
    var meta = reactionMeta(curId);
    var isHeart = meta && (meta.effect_text === "/-heart" || (!meta.effect_text && curId === 1));
    var iconNode = isHeart ? tnIcon("heart") : h("span", { class: "tn-react-em" }, reactionEmojiOf(meta));
    var labelText = (meta && (meta.name_vi || meta.name_en)) || "Thích";
    return [iconNode, h("span", {}, labelText)];
  }
  return [tnIcon("heart"), h("span", {}, "Thích")];
}

function renderReactSummaryNode(post) {
  var raw = post && Array.isArray(post.top_reactions) ? post.top_reactions : [];
  var sorted = raw
    .filter(function (r) { return r && Number(r.id) > 0 && Number(r.count) > 0; })
    .slice()
    .sort(function (a, b) { return Number(b.count) - Number(a.count); });
  var seen = {};
  var unique = [];
  for (var i = 0; i < sorted.length && unique.length < 3; i++) {
    var rid = Number(sorted[i].id);
    if (!seen[rid]) {
      seen[rid] = true;
      unique.push(rid);
    }
  }
  if (!unique.length) {
    return h("span", { class: "tn-react-summary tn-heart-dot" }, "♥");
  }
  return h("span", { class: "tn-react-summary" },
    unique.map(function (rid) {
      return h("span", { class: "tn-react-sum-em", "data-reaction-id": String(rid) }, reactionEmojiOf(reactionMeta(rid)));
    }));
}

var reactHoverTimer = null;
var reactCloseTimer = null;
var reactLongTimer = null;
var reactSuppressClickFid = "";
var reactSuppressClickUntil = 0;
function cancelReactTimers() {
  if (reactHoverTimer && typeof clearTimeout === "function") { clearTimeout(reactHoverTimer); reactHoverTimer = null; }
  if (reactCloseTimer && typeof clearTimeout === "function") { clearTimeout(reactCloseTimer); reactCloseTimer = null; }
  if (reactLongTimer && typeof clearTimeout === "function") { clearTimeout(reactLongTimer); reactLongTimer = null; }
}
function redrawReactTarget(detail) {
  if (detail && typeof renderModalBody === "function") renderModalBody();
  else if (typeof draw === "function") draw();
}
function openReactionBar(fid, detail) {
  if (!fid || !reactionList().length) return;
  cancelReactTimers();
  if (state.openReactBarFid !== fid) {
    state.openReactBarFid = fid;
    redrawReactTarget(detail);
  }
}
function scheduleCloseReactionBar(detail) {
  cancelReactTimers();
  if (!state.openReactBarFid) return;
  if (typeof setTimeout === "function") {
    reactCloseTimer = setTimeout(function () {
      reactCloseTimer = null;
      if (state.openReactBarFid) {
        state.openReactBarFid = "";
        redrawReactTarget(detail);
      }
    }, 250);
  }
}

function buildReactBarNode(post, curId, onSelect) {
  var items = reactionList().filter(function (r) { return r && r.enable_post !== false; });
  if (!items.length) return null;
  return h("div", { class: "tn-react-bar", role: "toolbar", "aria-label": "Chọn cảm xúc" },
    items.map(function (it) {
      var rid = Number(it.id);
      var label = String(it.name_vi || it.name_en || ("Cảm xúc " + rid));
      return h("button", {
        type: "button",
        class: "tn-react-opt" + (curId === rid ? " is-active" : ""),
        "data-reaction-id": String(rid),
        "aria-label": label,
        title: label,
        onclick: function (e) {
          if (e && e.stopPropagation) e.stopPropagation();
          onSelect(rid);
        },
      },
        h("span", { class: "tn-react-opt-em", "aria-hidden": "true" }, reactionEmojiOf(it)),
        h("span", { class: "tn-react-opt-lbl" }, label));
    }));
}

// Video trong feed tự phát tắt tiếng khi ≥60% khung lọt màn hình, dừng khi lướt qua; mỗi lúc một video.
var tnInlineObserver = null, tnInlineSound = null;
function abortInlineVideo(v) {
  if (!v) return;
  if (v.pause) v.pause();
  if (v.getAttribute && v.getAttribute("src")) {
    if (v.removeAttribute) v.removeAttribute("src");
    if (v.load) v.load();
  }
  if (v.parentNode && v.parentNode.classList) v.parentNode.classList.remove("tn-playing");
}
function pauseInlineVideos(abortUnfinished) {
  if (typeof document === "undefined" || !document.querySelectorAll) return;
  var vids = document.querySelectorAll("video.tn-inline-video");
  for (var i = 0; i < vids.length; i++) {
    if (abortUnfinished) {
      abortInlineVideo(vids[i]);
    } else {
      if (vids[i].pause) vids[i].pause();
      if (vids[i].parentNode && vids[i].parentNode.classList) vids[i].parentNode.classList.remove("tn-playing");
    }
  }
}
function bindInlineVideoState(v) {
  if (!v || v._tnInlineBound) return;
  v._tnInlineBound = true;
  v.onplaying = function () {
    if (v.parentNode && v.parentNode.classList) v.parentNode.classList.add("tn-playing");
  };
  var hidePlaying = function () {
    if (v.parentNode && v.parentNode.classList) v.parentNode.classList.remove("tn-playing");
  };
  v.onpause = hidePlaying;
  v.onended = hidePlaying;
  v.onerror = hidePlaying;
}
function setupInlineVideos(page) {
  if (tnInlineObserver) { tnInlineObserver.disconnect(); tnInlineObserver = null; }
  if (typeof IntersectionObserver !== "function" || !page || !page.querySelectorAll) return;
  tnInlineObserver = new IntersectionObserver(function (entries) {
    entries.forEach(function (en) {
      var v = en.target;
      if (en.isIntersecting && en.intersectionRatio >= 0.6 && !mediaViewerCleanup) {
        var all = page.querySelectorAll("video.tn-inline-video");
        for (var i = 0; i < all.length; i++) {
          if (all[i] === v) continue;
          if ((all[i].readyState || 0) < 2) abortInlineVideo(all[i]);
          else {
            if (all[i].pause) all[i].pause();
            if (all[i].parentNode && all[i].parentNode.classList) all[i].parentNode.classList.remove("tn-playing");
          }
        }
        bindInlineVideoState(v);
        if (!v.getAttribute("src") && v.dataset && v.dataset.src) v.setAttribute("src", v.dataset.src);
        var pr = v.play(); if (pr && pr.catch) pr.catch(function () {});
      } else if ((v.readyState || 0) < 2) {
        abortInlineVideo(v);
      } else {
        if (v.pause) v.pause();
        if (v.parentNode && v.parentNode.classList) v.parentNode.classList.remove("tn-playing");
      }
    });
  }, { threshold: [0, 0.6] });
  var vids = page.querySelectorAll("video.tn-inline-video");
  for (var i = 0; i < vids.length; i++) {
    bindInlineVideoState(vids[i]);
    tnInlineObserver.observe(vids[i]);
  }
}

var mediaViewerCleanup = null;
function closeMediaViewer() {
  if (mediaViewerCleanup) mediaViewerCleanup();
  mediaViewerCleanup = null;
}
function openMediaViewer(post, photos, index, startTime) {
  closeMediaViewer();
  var previousFocus = document.activeElement;
  var pos = index || 0, player = null, drag = null;
  var n = photos ? photos.length : 0;
  var liked = Boolean(post.is_liked || post.isLiked);
  // Màn xem ảnh như app: các ảnh xếp thành một dải, kéo theo ngón tay rồi bật sang ảnh kế.
  var track = photos ? h("div", { class: "tn-mv-track" }, photos.map(function (p, i) {
    return h("div", { class: "tn-mv-slide" }, h("img", { src: p.url, alt: "Ảnh " + (i + 1), referrerpolicy: "no-referrer", draggable: "false" }));
  })) : null;
  var dots = h("div", { class: "tn-mv-dots", "aria-hidden": "true" });
  var count = h("span", { class: "tn-media-count" });
  function setX(dx, anim) {
    if (!track || !track.style) return;
    track.style.transition = anim ? "transform .28s cubic-bezier(.2,.8,.2,1)" : "none";
    track.style.transform = "translateX(calc(" + (-pos * 100) + "% + " + dx + "px))";
  }
  function paint() {
    if (!photos) return;
    setX(0, true);
    count.textContent = (pos + 1) + "/" + n;
    dots.hidden = n < 2;
    dots.replaceChildren.apply(dots, photos.map(function (_, i) { return h("span", { class: i === pos ? "on" : "" }); }));
  }
  function move(delta) { if (!n) return; pos = Math.max(0, Math.min(n - 1, pos + delta)); paint(); }
  var stage = h("div", { class: "tn-media-stage",
    // Vuốt ngang: sang ảnh; vuốt XUỐNG: kéo cả màn theo tay, quá ngưỡng thì đóng (DragToCloseLayout của app).
    onpointerdown: function (e) {
      if (e.target && e.target.tagName === "VIDEO" && e.clientY > (stage.getBoundingClientRect ? stage.getBoundingClientRect().bottom - 64 : 1e9)) return;
      drag = { x: e.clientX, y: e.clientY == null ? 0 : e.clientY, t: Date.now(), dx: 0, dy: 0, axis: "" };
      if (stage.setPointerCapture && e.pointerId != null) stage.setPointerCapture(e.pointerId);
    },
    onpointermove: function (e) {
      if (!drag) return;
      drag.dx = e.clientX - drag.x; drag.dy = (e.clientY == null ? drag.y : e.clientY) - drag.y;
      if (!drag.axis && (Math.abs(drag.dx) > 8 || Math.abs(drag.dy) > 8)) drag.axis = Math.abs(drag.dy) > Math.abs(drag.dx) ? "y" : "x";
      if (drag.axis === "y") { if (viewer.style) { viewer.style.transition = "none"; viewer.style.transform = "translateY(" + Math.max(0, drag.dy) + "px)"; viewer.style.opacity = String(Math.max(0.4, 1 - Math.max(0, drag.dy) / 600)); } return; }
      if (!track || n < 2) return;
      var edge = (pos === 0 && drag.dx > 0) || (pos === n - 1 && drag.dx < 0); setX(edge ? drag.dx / 3 : drag.dx, false);
    },
    onpointerup: function () {
      if (!drag) return;
      var d = drag; drag = null;
      if (d.axis === "y") {
        if (d.dy > 120) { closeMediaViewer(); return; }
        if (viewer.style) { viewer.style.transition = "transform .2s ease-out, opacity .2s"; viewer.style.transform = ""; viewer.style.opacity = ""; }
        return;
      }
      if (!track || n < 2) return;
      var fast = Math.abs(d.dx) / Math.max(1, Date.now() - d.t) > 0.4;
      if (Math.abs(d.dx) > 60 || (fast && Math.abs(d.dx) > 15)) move(d.dx < 0 ? 1 : -1); else setX(0, true);
    },
    onpointercancel: function () { drag = null; setX(0, true); if (viewer.style) { viewer.style.transform = ""; viewer.style.opacity = ""; } } }, track, dots);
  var caption = String(post.caption || post.text || "");
  var capEl = caption ? h("p", { class: "tn-mv-caption", onclick: function () { capEl.classList.toggle("open"); } }, caption) : null;
  var curReactId = postCurrentReactionId(post);
  var likeCount = Number(post.like_count != null ? post.like_count : (post.likeCount || 0)) || 0;
  var viewerReactOpen = false;
  var vHoverTimer = null;
  var vCloseTimer = null;
  var vLongTimer = null;
  var vLongPressed = false;
  function clearViewerTimers() {
    if (vHoverTimer && typeof clearTimeout === "function") { clearTimeout(vHoverTimer); vHoverTimer = null; }
    if (vCloseTimer && typeof clearTimeout === "function") { clearTimeout(vCloseTimer); vCloseTimer = null; }
  }
  // Bấm số ⇒ bảng «N người bày tỏ cảm xúc» đè lên màn xem ảnh (không đóng màn xem ảnh), như app.
  var likeInfo = h("button", { type: "button", class: "tn-like-info", hidden: likeCount <= 0, "aria-label": "Người đã thích",
    onclick: function () { state.reactionsOnly = true; openPostModal(post, "likers_only"); } }, renderReactSummaryNode(post), h("span", {}, String(likeCount)));
  var likeBtnKids = buildLikeBtnKids(curReactId);
  var likeBtn = h("button", {
    type: "button",
    class: "tn-like-btn" + (curReactId > 0 ? " tn-liked tn-reacted-" + curReactId : ""),
    "aria-pressed": String(curReactId > 0),
    onpointerdown: function (e) {
      if (e && e.button === 2) return;
      vLongPressed = false;
      if (vLongTimer && typeof clearTimeout === "function") clearTimeout(vLongTimer);
      if (reactionList().length && typeof setTimeout === "function") {
        vLongTimer = setTimeout(function () {
          vLongTimer = null;
          vLongPressed = true;
          viewerReactOpen = true;
          syncViewerReactBar();
        }, 380);
      }
    },
    onpointerup: function () { if (vLongTimer && typeof clearTimeout === "function") { clearTimeout(vLongTimer); vLongTimer = null; } },
    onpointercancel: function () { if (vLongTimer && typeof clearTimeout === "function") { clearTimeout(vLongTimer); vLongTimer = null; } },
    oncontextmenu: function (e) {
      if (e && e.preventDefault) e.preventDefault();
      if (reactionList().length) { viewerReactOpen = true; syncViewerReactBar(); }
    },
    onclick: function () {
      if (vLongTimer && typeof clearTimeout === "function") { clearTimeout(vLongTimer); vLongTimer = null; }
      if (vLongPressed) { vLongPressed = false; return; }
      viewerReactOpen = false;
      syncViewerReactBar();
      Promise.resolve(typeof toggleReact === "function" ? toggleReact(post) : null).then(syncViewerLikeUi);
    },
  }, likeBtnKids[0], likeBtnKids[1]);
  var likeGroup = h("div", {
    class: "tn-like-group",
    onmouseenter: function () {
      clearViewerTimers();
      if (reactionList().length && !viewerReactOpen && typeof setTimeout === "function") {
        vHoverTimer = setTimeout(function () { vHoverTimer = null; viewerReactOpen = true; syncViewerReactBar(); }, 220);
      }
    },
    onmouseleave: function () {
      clearViewerTimers();
      if (viewerReactOpen && typeof setTimeout === "function") {
        vCloseTimer = setTimeout(function () { vCloseTimer = null; viewerReactOpen = false; syncViewerReactBar(); }, 250);
      }
    },
  }, likeBtn, likeInfo);
  function syncViewerLikeUi() {
    var cid = postCurrentReactionId(post);
    var cnt = Number(post.like_count != null ? post.like_count : (post.likeCount || 0)) || 0;
    var cls = "tn-like-btn" + (cid > 0 ? " tn-liked tn-reacted-" + cid : "");
    if (likeBtn.attrs) likeBtn.attrs.class = cls;
    if (typeof likeBtn.className === "string") likeBtn.className = cls;
    if (likeBtn.setAttribute) likeBtn.setAttribute("aria-pressed", String(cid > 0));
    var kids = buildLikeBtnKids(cid);
    if (likeBtn.replaceChildren) likeBtn.replaceChildren(kids[0], kids[1]);
    likeInfo.hidden = cnt <= 0;
    if (likeInfo.attrs) likeInfo.attrs.hidden = cnt <= 0;
    if (likeInfo.replaceChildren) likeInfo.replaceChildren(renderReactSummaryNode(post), h("span", {}, String(cnt)));
  }
  function syncViewerReactBar() {
    var cid = postCurrentReactionId(post);
    var bar = viewerReactOpen ? buildReactBarNode(post, cid, function (chosenId) {
      viewerReactOpen = false;
      syncViewerReactBar();
      var fn = typeof selectReact === "function"
        ? selectReact(post, chosenId, 1)
        : (typeof toggleReact === "function" ? toggleReact(post) : null);
      Promise.resolve(fn).then(syncViewerLikeUi);
    }) : null;
    if (likeGroup.replaceChildren) {
      if (bar) likeGroup.replaceChildren(likeBtn, likeInfo, bar);
      else likeGroup.replaceChildren(likeBtn, likeInfo);
    }
  }
  function openComments() { openPostModal(post, "comments_sheet"); }
  var viewer = h("div", { class: "tn-media-viewer", role: "dialog", "aria-modal": "true", tabindex: "-1", "aria-label": "Trình xem ảnh và video" },
    h("header", {},
      h("button", { type: "button", class: "tn-mv-icon", onclick: closeMediaViewer, "aria-label": "Quay lại" }, "←"),
      h("div", { class: "tn-mv-who" }, h("strong", {}, postAuthorName(post)), h("small", {}, formatTime(post.created_at_ms))),
      photos && n > 1 ? count : null,
      h("button", { type: "button", class: "tn-mv-icon", onclick: openComments, "aria-label": "Bình luận" }, tnIcon("comment"))),
    stage,
    h("footer", {}, capEl,
      h("div", { class: "tn-mv-acts" }, likeGroup,
        h("button", { type: "button", class: "tn-mv-cmt", onclick: openComments, "aria-label": "Bình luận" }, tnIcon("comment")))));
  function key(e) {
    if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); closeMediaViewer(); }
    if (e.key === "ArrowLeft") { e.preventDefault(); move(-1); }
    if (e.key === "ArrowRight") { e.preventDefault(); move(1); }
    if (e.key === "Tab") { var buttons = viewer.querySelectorAll("button,a,video"); if (buttons.length) { var first=buttons[0], last=buttons[buttons.length-1]; if (e.shiftKey && (document.activeElement===first || document.activeElement===viewer)) { e.preventDefault(); last.focus(); } else if (!e.shiftKey && document.activeElement===last) { e.preventDefault(); first.focus(); } } }
  }
  mediaViewerCleanup = function () { clearViewerTimers(); if (vLongTimer && typeof clearTimeout === "function") { clearTimeout(vLongTimer); vLongTimer = null; } document.removeEventListener("keydown", key, true); if (player) { player.pause(); player.removeAttribute("src"); player.load(); } viewer.remove(); if (previousFocus && previousFocus.focus) previousFocus.focus(); };
  document.addEventListener("keydown", key, true);
  document.body.append(viewer);
  viewer.focus();
  if (photos) { paint(); return; }
  var video = post.video || {}, origin = safeExternalHttpsUrl(video.origin || ""), hls = safeExternalHttpsUrl(video.hls || "");
  var url = origin || hls;
  if (!url) return;
  // No local hls.js is bundled. HLS-only URLs use native playback or the external link.
  var isHls = /\.m3u8(?:$|[?#])/i.test(url) || (!origin && !!hls);
  var playUrl = (!isHls && typeof timelineVideoUrl === "function") ? timelineVideoUrl(url) : url;
  var vThumb = timelineImgUrl(video.thumb || "");
  var seekAt = (typeof startTime === "number" && Number.isFinite(startTime) && startTime > 0.25) ? startTime : 0;
  var timing = { tOpen: Date.now(), tPoster: 0, tMeta: 0, tFirstFrame: 0, proxied: playUrl !== url };
  viewer.__videoTiming = timing;
  var posterCover = vThumb ? h("img", {
    class: "tn-mv-poster",
    src: vThumb,
    alt: "",
    referrerpolicy: "no-referrer",
    onload: function () { if (timing && !timing.tPoster) timing.tPoster = Date.now(); },
  }) : null;
  var loadingEl = h("div", { class: "tn-mv-loading", role: "status", "aria-live": "polite" },
    h("span", { class: "tn-mv-spinner", "aria-hidden": "true" }),
    h("span", {}, "Đang tải video…"));
  var fallback = h("a", { href: url, target: "_blank", rel: "noopener noreferrer", referrerpolicy: "no-referrer", hidden: true }, "Mở video");
  function markFirstFrame(hidePoster) {
    if (timing && !timing.tFirstFrame) timing.tFirstFrame = Date.now();
    loadingEl.hidden = true;
    if (hidePoster && posterCover) posterCover.hidden = true;
  }
  player = h("video", {
    controls: true,
    playsinline: true,
    preload: "metadata",
    referrerpolicy: "no-referrer",
    onloadedmetadata: function () {
      if (timing && !timing.tMeta) timing.tMeta = Date.now();
      if (seekAt > 0.25) {
        try { player.currentTime = seekAt; } catch (e) { /* bỏ qua nếu chưa tua được */ }
      }
    },
    onloadeddata: function () { markFirstFrame(true); },
    oncanplay: function () { markFirstFrame(false); },
    onplaying: function () { markFirstFrame(true); },
    onwaiting: function () { loadingEl.hidden = false; },
    onerror: function () { loadingEl.hidden = true; fallback.hidden = false; },
  });
  var stageKids = [];
  if (posterCover) stageKids.push(posterCover);
  stageKids.push(player, loadingEl, fallback);
  stage.replaceChildren.apply(stage, stageKids);
  if (!isHls || (player.canPlayType && player.canPlayType("application/vnd.apple.mpegurl"))) {
    pauseInlineVideos(true);
    player.src = playUrl;
    // Trình duyệt chặn phát có tiếng khi thiếu thao tác thật ⇒ phát tắt tiếng, bật tiếng bằng thanh điều khiển.
    var promise = player.play(); if (promise && promise.catch) promise.catch(function () { player.muted = true; var p2 = player.play(); if (p2 && p2.catch) p2.catch(function () {}); });
  } else {
    loadingEl.hidden = true;
    player.hidden = true;
    fallback.hidden = false;
  }
}

function timelineDark() {
  var root = document.documentElement;
  return typeof getComputedStyle === "function" && getComputedStyle(root).colorScheme === "dark";
}

function renderAlbum(post, photos) {
  if (post.ftype !== 23 || !post.album) return photos;
  var album = post.album, theme = album.theme || {}, decor = theme.decor_item || {};
  var colors = (timelineDark() && theme.content_dm) || theme.content || {};
  var style = [], bg = argbToCss(decor.bg_color), stroke = argbToCss(decor.bg_stroke_color);
  if (bg) style.push("background:" + (timelineDark() ? "color-mix(in srgb," + bg + " 15%,var(--surface-2))" : bg));
  if (stroke) style.push("border-color:" + stroke);
  var image = timelineImgUrl(decor.image_url || "");
  return h("section", { class: "tn-album", style: style.join(";") },
    image ? h("img", { class: "tn-album-decor", src: image, alt: "", loading: "lazy" }) : null,
    h("strong", { style: "color:" + (argbToCss(colors.title_color) || "var(--text)") }, album.title || "Album"),
    photos || (timelineImgUrl(album.thumb) ? h("img", { class: "tl-photo", src: timelineImgUrl(album.thumb), alt: "Album", loading: "lazy" }) : null),
    h("span", { style: "color:" + (argbToCss(colors.desc_color || colors.text_color_01) || "var(--muted)") }, album.description || ""));
}

function renderPostCard(post, detail) {
  if (!post || typeof post !== "object") return null;
  var fid = postIdOf(post);
  var authorUid = postAuthorUid(post);
  var authorName = postAuthorName(post);
  var authorAv = postAuthorAvatar(post);
  var timeLabel = formatTime(post.created_at_ms || post.createdAtMs || post.created_at || post.ts);
  var privacyLabel = postPrivacyLabel(post);
  var caption = String(post.caption || post.text || (typeof post.content === "string" ? post.content : ""));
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
  var fgCss = textColorCss(fgRaw);
  var isTypo = Boolean((post.typofeed && post.typofeed !== 0) || tfInfo || bgCss);

  var catItem = (post.typofeed && post.typofeed !== 0 && post.typofeed !== true) ? catalogItem(post.typofeed) : null;
  var contentNode = null;
  if (caption) {
    if (catItem && (ftype === 1 || ftype === 0)) {
      // Bài dùng nền ảnh (typofeed_info có thể rỗng): tra danh mục thật theo mã nền.
      contentNode = h("div", { class: "tl-typofeed tn-typo-img", style: catalogStyle(catItem, caption, tfInfo) }, caption);
      if (typeof scheduleTypoMeasure === "function") scheduleTypoMeasure(contentNode, catItem, caption);
    } else if ((ftype === 1 && tfInfo) || (post.typofeed === true && bgCss)) {
      var typoParts = [];
      if (bgCss) typoParts.push("background:" + bgCss);
      if (fgCss) typoParts.push("color:" + fgCss);
      var ratio = Number(tfInfo && tfInfo.ratio);
      if (Number.isFinite(ratio) && ratio > 0) typoParts.push("aspect-ratio:" + ratio);
      typoParts.push("text-align:" + (!tfInfo || tfInfo.align === 1 ? "center" : tfInfo.align === 2 ? "right" : "left"));
      contentNode = h("div", { class: "tl-typofeed", style: typoParts.join(";") }, caption);
    } else {
      contentNode = h("div", { class: "tl-caption" + (isTypo ? " tn-styled-text" : ""), style: fgCss ? "color:" + fgCss : "" }, caption);
    }
  }

  var photosNode = renderAlbum(post, renderPhotoGrid(post, Boolean(detail)));

  var stickerId = Number(post.sticker_id || (post.sticker && post.sticker.id) || 0);
  var stickerImg = timelineImgUrl(post.sticker_url || (post.sticker && (post.sticker.url || post.sticker.thumb)) || "");
  var stickerNode = null;
  if (stickerImg) {
    stickerNode = h("div", { class: "tn-post-sticker" },
      h("img", { class: "tn-sticker-img", src: stickerImg, alt: stickerId > 0 ? "Sticker #" + stickerId : "Sticker", loading: "lazy", referrerpolicy: "no-referrer" }));
  } else if (stickerId > 0 && !photosNode) {
    stickerNode = h("div", { class: "tn-post-sticker" },
      h("span", { class: "tn-sticker-badge" }, "Sticker #" + stickerId));
  }

  var linkObj = post.link_preview || post.link || null;
  var linkNode = null;
  if (ftype === 7 || linkObj) {
    var lUrlRaw = (linkObj && (linkObj.url || linkObj.href)) || post.link_href || post.link_url || "";
    var lTitle = String((linkObj && (linkObj.title || linkObj.name)) || post.link_title || lUrlRaw || "Liên kết");
    var lDesc = String((linkObj && (linkObj.desc || linkObj.description || linkObj.source)) || post.link_desc || "");
    var lThumb = timelineImgUrl((linkObj && (linkObj.thumb || linkObj.image || linkObj.thumbnail || linkObj.thumb_url)) || post.link_image_original || post.link_image || post.link_thumb || "");
    var safeLink = safeExternalHttpsUrl(lUrlRaw);
    var linkInner = h("div", { class: "tl-link-card" },
      lThumb ? h("img", { class: "tl-link-thumb", src: lThumb, alt: "", loading: "lazy", referrerpolicy: "no-referrer" }) : null,
      h("div", { class: "tl-link-info" },
        safeLink ? h("div", { class: "tl-link-domain" }, new URL(safeLink).hostname) : null,
        h("div", { class: "tl-link-title" }, lTitle),
        h("div", { class: "tl-link-source" }, (linkObj && linkObj.source) || post.link_source || ""),
        lDesc ? h("div", { class: "tl-link-desc" }, lDesc) : null,
        safeLink ? h("a", { class: "tl-link-url", href: safeLink, target: "_blank", rel: "noopener noreferrer" }, safeLink) : null));
    linkNode = linkInner;
  }

  var videoNode = null;
  if (ftype === 17 || post.video || post.has_video) {
    var video = post.video || {};
    var vThumb = timelineImgUrl(video.thumb || "");
    var origin = safeExternalHttpsUrl(video.origin || ""), hls = safeExternalHttpsUrl(video.hls || "");
    // Như app: video tự phát TẮT TIẾNG ngay trong feed khi lướt tới (setupInlineVideos), nút loa góc
    // dưới phải; bấm vào video ⇒ trình phát toàn màn hình. Khung theo đúng tỉ lệ rộng/cao của video.
    var vw = Number(video.width) || 0, vh = Number(video.height) || 0;
    var inlineSrc = origin ? (typeof timelineVideoUrl === "function" ? timelineVideoUrl(origin) : origin) : "";
    var inline = inlineSrc ? h("video", { class: "tn-inline-video", muted: true, playsinline: true, loop: true, preload: "metadata",
      referrerpolicy: "no-referrer", "data-src": inlineSrc }) : null;
    if (inline) inline.muted = true;
    var speakerBtnRef = null;
    videoNode = h("div", { class: "tl-video-card tn-video-inline", style: vw > 0 && vh > 0 ? "aspect-ratio:" + vw + "/" + vh : "" },
      vThumb ? h("img", { class: "tl-video-thumb", src: vThumb, alt: "Ảnh video", loading: "lazy", referrerpolicy: "no-referrer" }) : null,
      inline,
      h("button", { type: "button", class: "tn-video-play", disabled: !origin && !hls, "aria-label": "Phát video", onclick: function () {
        var startAt = (inline && Number.isFinite(inline.currentTime) && inline.currentTime > 0.25) ? inline.currentTime : 0;
        if (inline && inline.pause) inline.pause();
        pauseInlineVideos(true);
        openMediaViewer(post, null, 0, startAt);
      } }, h("span", { class: "tn-play-ic" }, "▶")),
      inline ? h("button", { type: "button", class: "tn-speaker", "aria-label": "Bật tiếng", onclick: function (e) {
        if (e && e.stopPropagation) e.stopPropagation();
        inline.muted = !inline.muted;
        var btn = (e && e.currentTarget) || speakerBtnRef;
        btn.setAttribute("aria-label", inline.muted ? "Bật tiếng" : "Tắt tiếng");
        btn.replaceChildren(tnIcon(inline.muted ? "speaker_off" : "speaker"));
        if (!inline.muted) { tnInlineSound = inline; if (inline.paused && inline.play) { var pr = inline.play(); if (pr && pr.catch) pr.catch(function () {}); } }
      } }, tnIcon("speaker_off")) : null);
  }
  var song = post.song && post.song.name ? h("div", { class: "tn-song" }, "♪ " + post.song.name) : null;
  var location = post.location && (post.location.desc || post.location.name);
  var tags = Array.isArray(post.tags) ? post.tags.map(function (t) { return t && (t.name || t.dpn || t.display_name) || ""; }).filter(Boolean) : [];
  var contextNode = location || tags.length ? h("div", { class: "tn-context" },
    (tags.length ? "với " + tags.join(", ") : "") + (location ? (tags.length ? " · " : "") + "tại " + location : "")) : null;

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

  var curReactId = postCurrentReactionId(post);
  var likeBtnKids = buildLikeBtnKids(curReactId);
  var reactBarNode = (state && state.openReactBarFid === fid)
    ? buildReactBarNode(post, curReactId, function (chosenId) {
        cancelReactTimers();
        state.openReactBarFid = "";
        if (typeof selectReact === "function") selectReact(post, chosenId, 1);
        else if (typeof toggleReact === "function") toggleReact(post);
      })
    : null;

  var metaBits = [timeLabel, privacyLabel].filter(Boolean);
  return h("article", { class: "tl-card tn-post", "data-fid": fid },
    h("div", { class: "tl-card-head" },
      makeAvatar(authorAv, authorName, authorUid, "sm"),
      h("div", { class: "tl-author" },
        h("div", { class: "tl-author-name" }, authorName),
        metaBits.length ? h("div", { class: "tl-author-time" }, metaBits.join(" — ")) : null),
      isMine ? h("details", { class: "tn-more tn-post-more" },
        h("summary", { "aria-label": "Tuỳ chọn bài viết" }, tnIcon("more")),
        h("div", { class: "tn-more-menu" },
          h("button", { type: "button", class: "tl-delete-btn", onclick: function () { deletePost(post); } }, "Xoá bài viết"))) : null),
    groupTitle ? h("div", { class: "tl-group-title" }, groupTitle) : null,
    contentNode,
    photosNode,
    stickerNode,
    song,
    contextNode,
    linkNode,
    videoNode,
    latestNode,
    h("div", { class: "tl-actions tn-interact" },
      h("div", {
        class: "tn-like-group",
        onmouseenter: function () {
          cancelReactTimers();
          if (fid && reactionList().length && state.openReactBarFid !== fid && typeof setTimeout === "function") {
            reactHoverTimer = setTimeout(function () { reactHoverTimer = null; openReactionBar(fid, detail); }, 220);
          }
        },
        onmouseleave: function () { scheduleCloseReactionBar(detail); },
      },
        h("button", {
          type: "button",
          class: "tl-react-btn tn-like-btn" + (curReactId > 0 ? " tn-liked tn-reacted-" + curReactId : ""),
          "aria-pressed": String(curReactId > 0),
          "aria-label": curReactId > 0 ? "Bỏ thích" : "Thích",
          onpointerdown: function (e) {
            if (e && e.button === 2) return;
            reactSuppressClickFid = "";
            reactSuppressClickUntil = 0;
            if (reactLongTimer && typeof clearTimeout === "function") { clearTimeout(reactLongTimer); reactLongTimer = null; }
            if (fid && reactionList().length && typeof setTimeout === "function") {
              reactLongTimer = setTimeout(function () {
                reactLongTimer = null;
                reactSuppressClickFid = fid;
                reactSuppressClickUntil = Date.now() + 800;
                openReactionBar(fid, detail);
              }, 380);
            }
          },
          onpointerup: function () { if (reactLongTimer && typeof clearTimeout === "function") { clearTimeout(reactLongTimer); reactLongTimer = null; } },
          onpointercancel: function () { if (reactLongTimer && typeof clearTimeout === "function") { clearTimeout(reactLongTimer); reactLongTimer = null; } },
          oncontextmenu: function (e) {
            if (e && e.preventDefault) e.preventDefault();
            openReactionBar(fid, detail);
          },
          onclick: function () {
            if (reactLongTimer && typeof clearTimeout === "function") { clearTimeout(reactLongTimer); reactLongTimer = null; }
            if (reactSuppressClickFid === fid && Date.now() <= reactSuppressClickUntil) {
              reactSuppressClickFid = "";
              reactSuppressClickUntil = 0;
              return;
            }
            cancelReactTimers();
            if (state && state.openReactBarFid) state.openReactBarFid = "";
            toggleReact(post);
          },
        }, likeBtnKids[0], likeBtnKids[1]),
        h("button", {
          type: "button",
          class: "tl-likers-btn tn-like-info",
          hidden: likeCount <= 0,
          "aria-label": "Người đã thích (" + likeCount + ")",
          onclick: function () { state.reactionsOnly = true; if (!detail) openPostModal(post, "likers_only"); else if (typeof renderModalBody === "function") renderModalBody(); },
        }, renderReactSummaryNode(post), String(likeCount)),
        reactBarNode),
      h("button", {
        type: "button",
        class: "tl-comment-btn tn-comment-btn",
        "aria-label": "Mở bình luận (" + commentCount + ")",
        onclick: function () { if (detail) { var input = viewElement("tl-comment-in"); if (input) input.focus(); } else openPostModal(post); },
      }, tnIcon("comment"), commentCount > 0 ? h("span", {}, String(commentCount)) : null)));
}

function renderLoggedInView() {
  var st = state.status || {};
  var wrap = h("div", { class: "tl-wrap tn-wall" });
  function openComposer() {
    state.composeExpanded = true;
    draw();
    var input = viewElement("tl-compose-text");
    if (input) input.focus();
  }
  var identityBits = [];
  if (st.uid_masked) identityBits.push(String(st.uid_masked));
  else if (st.uid != null) identityBits.push("UID " + String(st.uid));
  if (st.phone_masked) identityBits.push(String(st.phone_masked));

  function readImagePreview(f, onResult) {
    if (!f || (f.type && !/^image\/(jpeg|png|webp)$/.test(f.type)) || typeof FileReader === "undefined") return;
    var reader = new FileReader();
    reader.onload = function () { onResult(reader.result); };
    reader.readAsDataURL(f);
  }

  var fileInput = h("input", {
    id: "tl-compose-file",
    class: "tn-file-input",
    type: "file",
    accept: "image/jpeg,image/png,image/webp",
    onchange: function (e) {
      var f = e.target.files && e.target.files[0];
      if (!f) {
        state.selectedFile = null;
        state.composePreview = "";
        draw();
        return;
      }
      clearMediaConflicts("photo");
      state.selectedFile = f;
      state.composeExpanded = true;
      state.composePreview = "";
      state.composeErr = "";
      readImagePreview(f, function (resUrl) {
        if (state.selectedFile !== f) return;
        state.composePreview = resUrl;
        draw();
      });
      draw();
    },
  });

  var videoInput = h("input", {
    id: "tl-compose-video",
    class: "tn-file-input",
    type: "file",
    accept: "video/mp4,video/quicktime,video/webm",
    onchange: function (e) {
      var vf = e.target.files && e.target.files[0];
      if (!vf) return;
      if (typeof vf.size === "number" && vf.size > 100 * 1024 * 1024) {
        state.composeErr = "Video vượt quá giới hạn 100 MiB.";
        draw();
        return;
      }
      clearMediaConflicts("video");
      revokeVideoPreviewUrl(state.selectedVideo);
      var previewUrl = (typeof URL !== "undefined" && typeof URL.createObjectURL === "function") ? URL.createObjectURL(vf) : "";
      var vObj = { file: vf, name: vf.name || "video.mp4", size: Number(vf.size) || 0, width: 720, height: 1280, previewUrl: previewUrl };
      state.selectedVideo = vObj;
      state.composeExpanded = true;
      state.composeErr = "";
      if (previewUrl && typeof document !== "undefined" && typeof document.createElement === "function") {
        try {
          var probe = document.createElement("video");
          probe.preload = "metadata";
          probe.onloadedmetadata = function () {
            if (state.selectedVideo !== vObj) return;
            if (probe.videoWidth > 0 && probe.videoHeight > 0) {
              vObj.width = probe.videoWidth;
              vObj.height = probe.videoHeight;
              draw();
            }
          };
          probe.src = previewUrl;
        } catch (_) {}
      }
      draw();
    },
  });

  var albumInput = h("input", {
    id: "tl-compose-album",
    class: "tn-file-input",
    type: "file",
    accept: "image/jpeg,image/png,image/webp",
    multiple: true,
    onchange: function (e) {
      var files = e.target.files ? Array.prototype.slice.call(e.target.files) : [];
      if (!files.length) return;
      if (files.length > 20) {
        files = files.slice(0, 20);
        showToast("Tối đa 20 ảnh mỗi album");
      }
      if (files.length === 1) {
        var single = files[0];
        clearMediaConflicts("photo");
        state.selectedFile = single;
        state.composeExpanded = true;
        state.composePreview = "";
        state.composeErr = "";
        readImagePreview(single, function (resUrl) {
          if (state.selectedFile !== single) return;
          state.composePreview = resUrl;
          draw();
        });
        draw();
        return;
      }
      clearMediaConflicts("album");
      state.composeExpanded = true;
      state.composeErr = "";
      var entries = files.map(function (af) {
        return { file: af, preview: "", width: 0, height: 0 };
      });
      state.selectedAlbumFiles = entries;
      entries.forEach(function (entry) {
        readImagePreview(entry.file, function (resUrl) {
          if (state.selectedAlbumFiles.indexOf(entry) < 0) return;
          entry.preview = resUrl;
          draw();
        });
      });
      draw();
    },
  });

  // Ô soạn nhanh đầu Nhật ký (timeline_fpf_entry_layout: ảnh đại diện 40dp + «Hôm nay bạn thế nào?»,
  // hàng chip bên dưới).
  function promote(label, iconName, cls, onclick) {
    return h("button", { type: "button", class: "tn-promote " + cls, onclick: onclick }, tnIcon(iconName), h("span", {}, label));
  }
  wrap.append(h("div", { class: "tn-entry" },
    h("div", { class: "tn-entry-row" },
      h("button", { type: "button", class: "tn-compose-prompt", onclick: openComposer },
        makeAvatar(st.avatar_url || "", st.display_name || "Tôi", st.uid || "", "sm"),
        h("span", {}, state.composeText || "Hôm nay bạn thế nào?")),
      h("details", { class: "tn-more tn-session" },
        h("summary", { "aria-label": "Phiên Điện thoại" }, tnIcon("more")),
        h("div", { class: "tn-more-menu" },
          h("div", { class: "tn-session-info" },
            h("strong", {}, st.display_name || "Tài khoản điện thoại"),
            h("span", {}, identityBits.join(" · ")),
            h("span", { class: "tl-conn-badge " + (st.connected ? "ok" : "warn") }, st.connected ? "Đã kết nối" : "Chờ kết nối")),
          h("button", { id: "tl-refresh-btn", type: "button", onclick: function () { refresh(); } }, "Làm mới"),
          h("button", { id: "tl-logout-btn", type: "button", onclick: doMobileLogout }, "Đăng xuất điện thoại")))),
    h("div", { class: "tn-promote-row" },
      promote("Ảnh", "image", "tn-c-photo", function () { openComposer(); fileInput.click(); }),
      promote("Video", "video", "tn-c-video", function () { openComposer(); videoInput.click(); }),
      promote("Album", "album", "tn-c-album", function () { openComposer(); albumInput.click(); }),
      promote("Nền chữ", "typo", "tn-c-typo", function () {
        // Như app: vào bộ soạn KHÔNG có nền, mở sẵn bảng chọn nền.
        clearMediaConflicts("typo");
        state.composeBgOpen = true;
        openComposer();
      }))));

  if (st.expired_reason) {
    wrap.append(h("p", { class: "notice bad", role: "alert" }, String(st.expired_reason)));
  }

  var notifStrip = h("div", { id: "tl-notif-strip", class: "tl-notif-strip", role: "region", "aria-label": "Thông báo Tường nhà" });
  wrap.append(notifStrip);

  var privacySel = h("select", {
    id: "tl-compose-privacy",
    class: "tn-privacy-chip",
    "aria-label": "Ai được xem bài viết",
    onchange: function (e) {
      var val = e.target.value;
      if (val === "friends" || val === "only_me") {
        state.composePrivacy = val;
        state.composePrivacyIds = [];
        state.composePrivSource = "";
        state.composePrivPickerOpen = false;
      } else if (val === "some" || val === "except") {
        state.composePrivacy = val;
      }
      draw();
    },
  },
    h("option", { value: "only_me", selected: state.composePrivacy === "only_me" }, "Chỉ mình tôi"),
    h("option", { value: "friends", selected: state.composePrivacy === "friends" }, "Tất cả bạn bè"),
    h("option", { value: "some", selected: state.composePrivacy === "some" }, "Một số bạn bè"),
    h("option", { value: "except", selected: state.composePrivacy === "except" }, "Bạn bè ngoại trừ"));
  privacySel.value = state.composePrivacy;

  // Ai được xem (như bảng «Ai được xem bài đăng này?» của app). Mã quyền theo APK PrivacyInfo:
  // 0 bạn bè, 1 chỉ mình tôi, 2 một số bạn bè, 3 bạn bè ngoại trừ.
  var privIdCount = Array.isArray(state.composePrivacyIds) ? state.composePrivacyIds.length : 0;
  var PRIV = {
    friends: { title: "Bạn bè", sub: "Trừ bạn bè đã bị chặn xem", icon: "friends" },
    only_me: { title: "Mình tôi", sub: "Chỉ mình bạn được xem", icon: "lock" },
    some: {
      title: privIdCount > 0 ? ("Một số bạn bè (" + privIdCount + ")") : "Một số bạn bè",
      sub: "Chỉ " + privIdCount + " bạn bè được xem",
      icon: "tag",
    },
    except: {
      title: "Bạn bè ngoại trừ (" + privIdCount + ")",
      sub: "Trừ " + privIdCount + " bạn bè đã chọn",
      icon: "friends",
    },
  };
  var privCur = PRIV[state.composePrivacy] || PRIV.only_me;

  function openPrivacyPicker(mode) {
    state.composePrivPickerOpen = true;
    state.composePrivMode = mode;
    state.composePrivQuery = "";
    state.composePrivManualUid = "";
    state.composePrivErr = "";
    if (mode === "some_groups") {
      state.selectedPrivGroup = null;
      state.privGroupMembers = [];
      state.privGroupErr = "";
      state.composePrivDraft = [];
      if (!state.contactsLoaded && !state.contactsLoading) loadContactsForPrivacy();
      if (!state.friendsList.length && !state.friendsLoading) loadFriends();
    } else if (mode === "some" || mode === "some_contacts") {
      var listSome = availablePrivacyFriends(mode);
      var nameMapSome = {};
      listSome.forEach(function (f) { nameMapSome[String(f.uid)] = f.name; });
      if (state.composePrivacy === "some" && Array.isArray(state.composePrivacyIds) && state.composePrivacyIds.length) {
        state.composePrivDraft = state.composePrivacyIds.slice(0, 100).map(function (u) {
          var su = String(u);
          return { uid: su, name: nameMapSome[su] || ("UID " + su) };
        });
      } else {
        state.composePrivDraft = [];
      }
      if (!state.friendsList.length && !state.friendsLoading) loadFriends();
      if (!state.contactsLoaded && !state.contactsLoading) loadContactsForPrivacy();
    } else if (mode === "except") {
      var listEx = availablePrivacyFriends("except");
      var nameMapEx = {};
      listEx.forEach(function (f) { nameMapEx[String(f.uid)] = f.name; });
      if (state.composePrivacy === "except" && Array.isArray(state.composePrivacyIds) && state.composePrivacyIds.length) {
        state.composePrivDraft = state.composePrivacyIds.slice(0, 100).map(function (u) {
          var su = String(u);
          return { uid: su, name: nameMapEx[su] || ("UID " + su) };
        });
      } else {
        state.composePrivDraft = [];
      }
      if (!state.friendsList.length && !state.friendsLoading) loadFriends();
    }
    draw();
  }

  function privRow(key, title, sub, icon, sublevel) {
    var on = false;
    if (key === "friends") on = state.composePrivacy === "friends";
    else if (key === "only_me") on = state.composePrivacy === "only_me";
    else if (key === "some") on = state.composePrivacy === "some" && (!state.composePrivSource || state.composePrivSource === "some");
    else if (key === "some_contacts") on = state.composePrivacy === "some" && state.composePrivSource === "some_contacts";
    else if (key === "some_groups") on = state.composePrivacy === "some" && state.composePrivSource === "some_groups";
    else if (key === "except") on = state.composePrivacy === "except";
    var opensPicker = (key === "some" || key === "some_contacts" || key === "some_groups" || key === "except");
    return h("button", {
      type: "button",
      class: "tn-priv-row" + (sublevel ? " tn-priv-sub-row" : ""),
      role: "radio",
      "aria-checked": String(on),
      "data-priv-key": key,
      onclick: function () {
        if (!opensPicker) {
          state.composePrivacy = key;
          state.composePrivacyIds = [];
          state.composePrivSource = "";
          state.composePrivPickerOpen = false;
          state.composePrivErr = "";
          privacySel.value = key;
          draw();
          return;
        }
        openPrivacyPicker(key);
      },
    },
      sublevel ? null : h("span", { class: "tn-radio" + (on ? " on" : "") }),
      icon ? tnIcon(icon, "tn-priv-ic") : (sublevel ? h("span", { class: "tn-radio" + (on ? " on" : "") }) : null),
      h("span", { class: "tn-priv-txt" }, h("strong", {}, title), h("small", {}, sub)),
      opensPicker ? h("span", { class: "tn-priv-go" }, "›") : null);
  }

  function renderPrivPickerPanel() {
    var mode = state.composePrivMode || "some";
    var isGroupMode = mode === "some_groups";
    var isGroupStep1 = isGroupMode && !state.selectedPrivGroup;
    var isGroupStep2 = isGroupMode && Boolean(state.selectedPrivGroup);
    var pickerTitle = mode === "some_contacts" ? "Bạn bè từ danh bạ"
      : (isGroupStep1 ? "Chọn nhóm"
      : (isGroupStep2 ? ("Thành viên: " + state.selectedPrivGroup.name)
      : (mode === "except" ? "Bạn bè ngoại trừ…" : "Chọn bạn bè được xem")));

    var headDone = isGroupStep1 ? null : h("button", {
      id: "tl-priv-picker-done",
      type: "button",
      class: "tn-priv-done",
      onclick: function () {
        if (!state.composePrivDraft.length) {
          state.composePrivErr = "Vui lòng chọn ít nhất 1 bạn bè.";
          draw();
          return;
        }
        state.composePrivacy = (state.composePrivMode === "except") ? "except" : "some";
        state.composePrivacyIds = state.composePrivDraft.map(function (x) { return String(x.uid); });
        state.composePrivSource = state.composePrivMode;
        state.composePrivPickerOpen = false;
        state.composePrivOpen = false;
        state.composePrivErr = "";
        privacySel.value = state.composePrivacy;
        draw();
      },
    }, "XONG");

    var head = h("div", { class: "tn-priv-head tn-priv-picker-head" },
      h("button", {
        id: "tl-priv-picker-back",
        type: "button",
        class: "tn-back",
        "aria-label": "Quay lại",
        onclick: function () {
          if (isGroupStep2) {
            state.selectedPrivGroup = null;
            state.privGroupMembers = [];
            state.privGroupErr = "";
            state.composePrivDraft = [];
            state.composePrivQuery = "";
            state.composePrivErr = "";
          } else {
            state.composePrivPickerOpen = false;
            state.composePrivErr = "";
          }
          draw();
        },
      }, "←"),
      h("strong", {}, pickerTitle),
      headDone);

    var listEl = h("div", { class: "tn-priv-list" });
    var allGroups = isGroupStep1 ? availablePrivacyGroups() : [];
    var allCandidates = isGroupStep2 ? (Array.isArray(state.privGroupMembers) ? state.privGroupMembers : []) : (isGroupStep1 ? [] : availablePrivacyFriends(mode));

    function renderGroupRows() {
      var qFold = foldViText(state.composePrivQuery).trim();
      var filtered = qFold
        ? allGroups.filter(function (g) { return foldViText(g.name).indexOf(qFold) >= 0 || foldViText(g.id).indexOf(qFold) >= 0; })
        : allGroups;
      if (!filtered.length) {
        return [h("p", { class: "inote" }, state.contactsLoading ? "Đang tải danh sách nhóm…" : "Không tìm thấy nhóm phù hợp.")];
      }
      return filtered.map(function (g) {
        return h("button", {
          type: "button",
          class: "tn-priv-group-item",
          "data-group-id": g.id,
          onclick: function () { loadGroupMembersForPrivacy(g); },
        },
          h("span", { class: "tn-priv-item-name" }, g.name),
          g.member_count != null ? h("span", { class: "tn-priv-group-meta" }, g.member_count + " thành viên") : null,
          h("span", { class: "tn-priv-go" }, "›"));
      });
    }

    function renderCandidateRows() {
      var qFold = foldViText(state.composePrivQuery).trim();
      var draftList = Array.isArray(state.composePrivDraft) ? state.composePrivDraft : [];
      var draftMap = {};
      draftList.forEach(function (d) { if (d && d.uid != null) draftMap[String(d.uid)] = true; });
      // Include manually added UIDs not in allCandidates
      var merged = allCandidates.slice();
      var seen = {};
      merged.forEach(function (m) { seen[String(m.uid)] = true; });
      if (!isGroupStep2) {
        draftList.forEach(function (d) {
          var du = String(d.uid);
          if (!seen[du]) {
            seen[du] = true;
            merged.push({ uid: du, name: d.name || ("UID " + du), avt: "" });
          }
        });
      }
      var filtered = qFold
        ? merged.filter(function (f) { return foldViText(f.name).indexOf(qFold) >= 0 || String(f.uid).toLowerCase().indexOf(qFold) >= 0; })
        : merged;
      if (!filtered.length) {
        var loadingAny = state.privGroupLoading || state.contactsLoading || state.friendsLoading;
        return [h("p", { class: "inote" }, loadingAny ? "Đang tải danh sách…" : "Không tìm thấy bạn phù hợp.")];
      }
      return filtered.map(function (f) {
        var uidStr = String(f.uid);
        var cb = h("input", {
          type: "checkbox",
          "data-priv-uid": uidStr,
          onchange: function (e) {
            var want = Boolean(e.target.checked);
            if (want) {
              if (state.composePrivDraft.some(function (x) { return String(x.uid) === uidStr; })) return;
              if (state.composePrivDraft.length >= 100) {
                e.target.checked = false;
                state.composePrivErr = "Chỉ được chọn tối đa 100 bạn bè.";
                draw();
                return;
              }
              state.composePrivDraft = state.composePrivDraft.concat([{ uid: uidStr, name: f.name }]);
              state.composePrivErr = "";
            } else {
              state.composePrivDraft = state.composePrivDraft.filter(function (x) { return String(x.uid) !== uidStr; });
              state.composePrivErr = "";
            }
            draw();
          },
        });
        cb.checked = Boolean(draftMap[uidStr]);
        return h("label", { class: "tn-priv-item" },
          cb,
          makeAvatar(f.avt || "", f.name, uidStr, "sm"),
          h("span", { class: "tn-priv-item-name" }, f.name));
      });
    }

    var searchIn = h("input", {
      id: "tl-priv-search",
      type: "text",
      class: "tn-priv-search",
      placeholder: isGroupStep1 ? "Tìm tên nhóm…" : "Tìm tên hoặc UID…",
      value: state.composePrivQuery || "",
      oninput: function (e) {
        state.composePrivQuery = e.target.value;
        var rows = isGroupStep1 ? renderGroupRows() : renderCandidateRows();
        listEl.replaceChildren.apply(listEl, rows);
      },
    });
    searchIn.value = state.composePrivQuery || "";

    listEl.replaceChildren.apply(listEl, isGroupStep1 ? renderGroupRows() : renderCandidateRows());

    var manualRow = null;
    if (!isGroupMode) {
      var manualIn = h("input", {
        id: "tl-priv-manual-uid",
        type: "text",
        inputmode: "numeric",
        placeholder: "Hoặc nhập UID bạn bè…",
        value: state.composePrivManualUid || "",
        oninput: function (e) { state.composePrivManualUid = e.target.value; },
      });
      manualIn.value = state.composePrivManualUid || "";
      manualRow = h("div", { class: "tn-priv-manual-row" },
        manualIn,
        h("button", {
          id: "tl-priv-manual-btn",
          type: "button",
          class: "btn sm",
          onclick: function () {
            var uidStr = String(state.composePrivManualUid || "").trim();
            var selfUid = String((state.status && state.status.uid != null ? state.status.uid : "") || currentUid() || "");
            if (!/^[1-9][0-9]*$/.test(uidStr) || uidStr === selfUid || uidStr === "100617995") {
              state.composePrivErr = "UID bạn bè không hợp lệ.";
              draw();
              return;
            }
            if (state.composePrivDraft.some(function (x) { return String(x.uid) === uidStr; })) {
              state.composePrivManualUid = "";
              state.composePrivErr = "";
              draw();
              return;
            }
            if (state.composePrivDraft.length >= 100) {
              state.composePrivErr = "Chỉ được chọn tối đa 100 bạn bè.";
              draw();
              return;
            }
            state.composePrivDraft = state.composePrivDraft.concat([{ uid: uidStr, name: "UID " + uidStr }]);
            state.composePrivManualUid = "";
            state.composePrivErr = "";
            draw();
          },
        }, "Thêm"));
    }

    var bodyKids = [searchIn];
    if (isGroupStep1) {
      if (state.contactsLoading) bodyKids.push(h("p", { class: "inote" }, "Đang tải danh sách nhóm…"));
      if (state.contactsErr) bodyKids.push(h("p", { class: "tn-priv-err" }, window.RaloErrors.text(state.contactsErr)));
      bodyKids.push(listEl);
    } else {
      bodyKids.push(h("p", { class: "tn-priv-count" }, "Đã chọn " + state.composePrivDraft.length + "/100"));
      if (isGroupStep2 && state.privGroupLoading) bodyKids.push(h("p", { class: "inote" }, "Đang tải thành viên nhóm…"));
      if (isGroupStep2 && state.privGroupErr) bodyKids.push(h("p", { class: "tn-priv-err" }, window.RaloErrors.text(state.privGroupErr)));
      if (mode === "some_contacts" && state.contactsErr) bodyKids.push(h("p", { class: "tn-priv-err" }, window.RaloErrors.text(state.contactsErr)));
      if (state.composePrivErr) bodyKids.push(h("p", { class: "tn-priv-err" }, window.RaloErrors.text(state.composePrivErr)));
      bodyKids.push(listEl);
      if (manualRow) bodyKids.push(manualRow);
    }

    return h("div", { class: "tn-priv-panel tn-priv-picker" },
      head,
      h("div", { class: "tn-priv-picker-body" }, bodyKids));
  }

  var privSheet = state.composePrivOpen ? h("div", { class: "tn-priv-sheet", role: "dialog", "aria-label": "Ai được xem bài đăng này?",
    onclick: function (e) { if (e.target === e.currentTarget) { state.composePrivOpen = false; state.composePrivPickerOpen = false; state.composePrivErr = ""; draw(); } } },
    state.composePrivPickerOpen
      ? renderPrivPickerPanel()
      : h("div", { class: "tn-priv-panel" },
          h("div", { class: "tn-priv-head" }, h("strong", {}, "Ai được xem bài đăng này?"),
            h("button", { type: "button", class: "tn-priv-done", onclick: function () { state.composePrivOpen = false; draw(); } }, "XONG")),
          privRow("friends", "Bạn bè", "Trừ bạn bè đã bị chặn xem", "friends"),
          privRow("only_me", "Mình tôi", "Chỉ mình bạn được xem", "lock"),
          privRow("some", "Một số bạn bè", "Chọn bạn bè được xem", "tag"),
          privRow("some_contacts", "Bạn bè từ danh bạ", "Chọn bạn bè được xem từ danh bạ", null, true),
          privRow("some_groups", "Bạn bè trong nhóm", "Chọn bạn bè được xem từ nhóm", null, true),
          privRow("except", "Bạn bè ngoại trừ…", "Chọn bạn bè không được xem", "friends"))) : null;

  // Chỉ mẫu có màu để xem trước: máy chủ trả nhiều mẫu typofeed_info=null (đo 13/12: 9/10).
  const previewable = state.typoPresets.filter(function (p) { return argbToCss(p.bg_color); });
  // Bảng chọn nền như app: «Không nền» + từng nhóm (MƯA, MÀU SẮC…) theo cate_order. Chưa tải được danh
  // mục thật thì dùng tạm các mẫu màu đã gặp trong feed.
  var cats = [];
  state.typoCatalog.slice().sort(function (a, b) { return (Number(a.cate_order) || 0) - (Number(b.cate_order) || 0); })
    .forEach(function (it) {
      if (!it || (!it.preview && !it.bg_url)) return;
      var title = String(it.cate_title || "");
      var g = cats.find(function (c) { return c.title === title; });
      if (!g) { g = { title: title, items: [] }; cats.push(g); }
      g.items.push(it);
    });
  var hasBg = cats.length > 0 || previewable.length > 0;
  // Như APK: chọn nền xong thì ĐÓNG bảng nền, quay về soạn chữ trên nền vừa chọn (chủ máy 19/12).
  function tnPickBg(key) {
    state.composePreset = key; state.composeBgOpen = false; draw();
    setTimeout(function () { var t = document.getElementById("tl-compose-text"); if (t) t.focus(); }, 0);
  }
  function bgTile(key, style, label) {
    return h("button", { type: "button", class: "tl-preset tn-bg-tile", "data-preset": key, "aria-pressed": String(state.composePreset === key),
      "aria-label": label, style: style, onclick: function () { tnPickBg(key); } });
  }
  var hasConflictingMedia = Boolean(
    state.selectedFile
    || (Array.isArray(state.selectedAlbumFiles) && state.selectedAlbumFiles.length > 0)
    || state.selectedVideo
    || state.composeSticker
    || state.composeLinkPreview
    || String(state.composeLinkUrl || "").trim()
  );
  const presets = !hasConflictingMedia && hasBg && state.composeBgOpen ? h("div", { class: "tn-bg-panel", role: "group", "aria-label": "Nền chữ" },
    h("div", { class: "tl-preset-list" },
      h("button", { type: "button", class: "tn-typo-none", "aria-pressed": String(!state.composePreset), "aria-label": "Không nền",
        onclick: function () { tnPickBg(""); } }, "Aa"),
      cats.length ? null : previewable.map(function (preset) {
        return bgTile(preset.id, "background:" + (argbToCss(preset.bg_color) || "transparent") + ";color:" + (textColorCss(preset.text_color) || "inherit"), "Nền màu");
      })),
    cats.map(function (g) {
      return h("div", { class: "tn-bg-cat" }, g.title ? h("div", { class: "tn-bg-cat-title" }, g.title.toUpperCase()) : null,
        h("div", { class: "tn-bg-grid" }, g.items.map(function (it) { return bgTile("c:" + it.id, catalogTileBgCss(it) || catalogBgCss(it), it.name || g.title || "Nền"); })));
    })) : null;
  const selectedCat = catalogItem(catalogIdOf(state.composePreset));
  const selectedPreset = selectedCat ? null : state.typoPresets.find(function (p) { return p.id === state.composePreset; });
  var typoOn = Boolean((selectedCat || selectedPreset) && !hasConflictingMedia);
  var composeText = h("textarea", {
    id: "tl-compose-text",
    class: typoOn ? "tn-typo-on" : "",
    style: !typoOn ? "" : selectedCat ? catalogStyle(selectedCat, state.composeText) : "background:" + argbToCss(selectedPreset.bg_color) + ";color:" + textColorCss(selectedPreset.text_color),
    rows: "4",
    placeholder: "Bạn đang nghĩ gì?",
    oninput: function (e) {
      state.composeText = e.target.value;
      if (selectedCat && e.target.style) {
        var fKey = typoFontKey(selectedCat);
        if (fKey && !typoFontReady[fKey]) {
          var typo = catalogTypography(selectedCat, state.composeText);
          e.target.style.fontSize = typo.fontSize > 0 ? typo.fontSize + "px" : "";
          e.target.style.lineHeight = typo.lineHeight > 0 ? typo.lineHeight + "px" : "";
          scheduleTypoMeasure(e.target, selectedCat, function () { return state.composeText; }, function () {
            return catalogIdOf(state.composePreset) === String(selectedCat.id) && viewElement("tl-compose-text") === e.target;
          });
        } else {
          applyCatalogTypography(e.target, selectedCat, state.composeText);
        }
      }
      var submit = viewElement("tl-compose-submit");
      if (submit) submit.disabled = Boolean(state.composeBusy || !canSubmitPost());
    },
  });
  composeText.value = state.composeText;
  if (typoOn && selectedCat) {
    scheduleTypoMeasure(composeText, selectedCat, function () { return state.composeText; }, function () {
      return catalogIdOf(state.composePreset) === String(selectedCat.id) && viewElement("tl-compose-text") === composeText;
    });
  }
  var composeSubmitBtn = h("button", {
    id: "tl-compose-submit",
    type: "submit",
    class: "tn-post-btn",
  }, state.composeBusy ? "Đang đăng…" : "Đăng");
  composeSubmitBtn.disabled = Boolean(state.composeBusy || !canSubmitPost());

  // Vị trí / check-in: lấy địa điểm gần đây từ /api/timeline/places theo toạ độ thiết bị + tìm kiếm.
  var loc = state.composeLocation;
  function formatPlaceDist(p) {
    if (!p) return "";
    if (p.distance_text) return String(p.distance_text);
    var d = p.distance != null ? Number(p.distance) : (p.distance_m != null ? Number(p.distance_m) : NaN);
    if (!Number.isFinite(d) || d < 0) return "";
    if (d < 1000) return Math.round(d) + " m";
    return (d / 1000).toFixed(1) + " km";
  }
  var locForm = null;
  if (state.composeLocOpen) {
    var locListEl = h("div", { class: "tn-loc-list" });
    function renderLocListItems() {
      var qRaw = String(state.composeLocQuery || "").trim();
      var qFold = foldViText(qRaw);
      var allPlaces = Array.isArray(state.composeLocPlaces) ? state.composeLocPlaces : [];
      var filtered = qFold
        ? allPlaces.filter(function (p) {
            if (!p) return false;
            return foldViText(p.name).indexOf(qFold) >= 0 || foldViText(p.address).indexOf(qFold) >= 0;
          })
        : allPlaces.filter(Boolean);
      var hasExact = qRaw && filtered.some(function (p) {
        return String(p.name || "").trim().toLowerCase() === qRaw.toLowerCase();
      });
      var items = [];
      if (qRaw && state.composeLocCoords && !hasExact) {
        items.push(h("button", {
          type: "button",
          class: "tn-loc-item tn-loc-custom",
          onclick: function () {
            state.composeLocation = {
              longitude: Number(state.composeLocCoords.longitude),
              latitude: Number(state.composeLocCoords.latitude),
              name: qRaw,
            };
            state.composeLocOpen = false;
            state.composeLocErr = "";
            draw();
          },
        }, h("span", { class: "tn-loc-item-name" }, "Dùng «" + qRaw + "» tại vị trí hiện tại")));
      }
      filtered.forEach(function (p) {
        var distText = formatPlaceDist(p);
        var addrText = String(p.address || "");
        items.push(h("button", {
          type: "button",
          class: "tn-loc-item",
          onclick: function () {
            if (p.lat == null || p.lng == null || !Number.isFinite(Number(p.lat)) || !Number.isFinite(Number(p.lng))) {
              state.composeLocErr = "Địa điểm này thiếu toạ độ hợp lệ.";
              draw();
              return;
            }
            state.composeLocation = {
              longitude: Number(p.lng),
              latitude: Number(p.lat),
              name: String(p.name || ""),
            };
            state.composeLocOpen = false;
            state.composeLocErr = "";
            draw();
          },
        },
          h("span", { class: "tn-loc-item-name" }, String(p.name || "")),
          (addrText || distText) ? h("span", { class: "tn-loc-item-addr" },
            addrText,
            (addrText && distText) ? " · " : "",
            distText ? h("span", { class: "tn-loc-item-dist" }, distText) : null) : null));
      });
      if (!items.length && !state.composeLocLoading && !state.composeLocErr) {
        items.push(h("p", { class: "tn-loc-status" }, "Chưa có địa điểm phù hợp."));
      }
      return items;
    }
    var locSearchIn = h("input", {
      id: "tl-loc-search",
      type: "text",
      placeholder: "Tìm tên địa điểm…",
      value: state.composeLocQuery || "",
      oninput: function (e) {
        state.composeLocQuery = e.target.value;
        locListEl.replaceChildren.apply(locListEl, renderLocListItems());
      },
      onkeydown: function (e) {
        if (e.key === "Enter") {
          e.preventDefault();
          fetchNearbyPlaces({
            lat: state.composeLocCoords ? state.composeLocCoords.latitude : null,
            lng: state.composeLocCoords ? state.composeLocCoords.longitude : null,
            q: state.composeLocQuery,
          });
        }
      },
    });
    locSearchIn.value = state.composeLocQuery || "";
    locListEl.replaceChildren.apply(locListEl, renderLocListItems());
    locForm = h("div", { class: "tn-tool-panel tn-loc-panel", role: "region", "aria-label": "Chọn vị trí" },
      h("div", { class: "tn-tool-panel-head" },
        h("strong", {}, "Chọn vị trí"),
        h("button", { type: "button", class: "tn-chip-x", onclick: function () { state.composeLocOpen = false; draw(); } }, "Đóng")),
      h("div", { class: "tn-panel-manual-row" },
        locSearchIn,
        h("button", {
          id: "tl-loc-search-btn",
          type: "button",
          class: "btn sm",
          onclick: function () {
            fetchNearbyPlaces({
              lat: state.composeLocCoords ? state.composeLocCoords.latitude : null,
              lng: state.composeLocCoords ? state.composeLocCoords.longitude : null,
              q: state.composeLocQuery,
            });
          },
        }, "Tìm")),
      state.composeLocLoading ? h("p", { class: "tn-loc-status" }, "Đang tìm địa điểm…") : null,
      (state.composeLocErr || (state.composeLocDenied && !state.composeLocCoords)) ? h("p", { class: "tn-loc-status" + (state.composeLocErr ? " tn-loc-err" : "") },
        state.composeLocErr ? window.RaloErrors.text(state.composeLocErr) : null,
        (state.composeLocErr && state.composeLocDenied && !state.composeLocCoords) ? " " : null,
        (state.composeLocDenied && !state.composeLocCoords) ? h("button", {
          type: "button",
          class: "tn-loc-retry",
          onclick: function () { requestDevicePlaces(); },
        }, "Lấy lại vị trí") : null) : null,
      locListEl);
  }

  function renderTagListItems(list) {
    var q = String(state.tagQuery || "").trim().toLowerCase();
    var filtered = q
      ? list.filter(function (f) { return f.name.toLowerCase().indexOf(q) >= 0 || f.uid.toLowerCase().indexOf(q) >= 0; })
      : list;
    if (!filtered.length) {
      return [h("p", { class: "inote" }, state.friendsLoading ? "Đang tải danh sách bạn bè…" : "Không tìm thấy bạn phù hợp.")];
    }
    return filtered.map(function (f) {
      var checked = state.composeTags.some(function (t) { return String(t.uid) === f.uid; });
      var cb = h("input", {
        type: "checkbox",
        "data-tag-uid": f.uid,
        onchange: function (e) {
          var want = Boolean(e.target.checked);
          if (want) {
            if (state.composeTags.some(function (t) { return String(t.uid) === f.uid; })) return;
            if (state.composeTags.length >= 20) {
              e.target.checked = false;
              showToast("Tối đa 20 người mỗi bài viết");
              return;
            }
            state.composeTags = state.composeTags.concat([f]);
          } else {
            state.composeTags = state.composeTags.filter(function (t) { return String(t.uid) !== f.uid; });
          }
          draw();
        },
      });
      cb.checked = checked;
      return h("label", { class: "tn-tag-item" },
        cb,
        makeAvatar(f.avt, f.name, f.uid, "sm"),
        h("span", { class: "tn-tag-name" }, f.name));
    });
  }

  var stickerPanel = null;
  if (state.composeStickerOpen) {
    var activePackItems = state.stickerPackId ? (state.stickerItemsByPack[state.stickerPackId] || []) : [];
    var stickerManualIn = h("input", {
      id: "tl-sticker-manual-id",
      type: "text",
      inputmode: "numeric",
      placeholder: "Hoặc nhập ID sticker…",
      value: state.stickerManualId || "",
      oninput: function (e) { state.stickerManualId = e.target.value; },
    });
    stickerManualIn.value = state.stickerManualId || "";
    stickerPanel = h("div", { class: "tn-tool-panel tn-sticker-panel", role: "region", "aria-label": "Chọn sticker" },
      h("div", { class: "tn-tool-panel-head" },
        h("strong", {}, "Sticker"),
        h("button", { type: "button", class: "tn-chip-x", onclick: function () { state.composeStickerOpen = false; draw(); } }, "Đóng")),
      state.stickerPacks.length ? h("div", { class: "tn-sticker-packs" },
        state.stickerPacks.map(function (pk) {
          var pid = Number(pk.id != null ? pk.id : pk.cate_id) || 0;
          var pName = String(pk.name || pk.title || ("Bộ " + pid));
          return h("button", {
            type: "button",
            class: "tn-sticker-pack-btn" + (state.stickerPackId === pid ? " is-active" : ""),
            "data-pack-id": String(pid),
            onclick: function () { state.stickerPackId = pid; loadStickerPackItems(pid); },
          }, pName);
        })) : null,
      state.stickerLoading ? h("p", { class: "inote" }, "Đang tải sticker…") : null,
      state.stickerErr ? h("p", { class: "notice bad" }, window.RaloErrors.text(state.stickerErr)) : null,
      activePackItems.length ? h("div", { class: "tn-sticker-grid" },
        activePackItems.map(function (sk) {
          var sid = Number(sk.id != null ? sk.id : sk.sticker_id) || 0;
          var sUrl = String(sk.url || sk.thumb || sk.sticker_url || "");
          var proxied = timelineImgUrl(sUrl);
          return h("button", {
            type: "button",
            class: "tn-sticker-btn" + (state.composeSticker && state.composeSticker.id === sid ? " is-active" : ""),
            "data-sticker-id": String(sid),
            "aria-label": "Sticker " + sid,
            onclick: function () {
              clearMediaConflicts("sticker");
              state.composeSticker = { id: sid, cate_id: Number(sk.cate_id != null ? sk.cate_id : state.stickerPackId) || 0, url: sUrl };
              state.composeStickerOpen = false;
              state.composeExpanded = true;
              state.composeErr = "";
              draw();
            },
          }, proxied
            ? h("img", { src: proxied, alt: "Sticker " + sid, loading: "lazy", referrerpolicy: "no-referrer" })
            : h("span", {}, "#" + sid));
        })) : (!state.stickerLoading && !state.stickerErr ? h("p", { class: "inote" }, "Chưa có sticker trong bộ này.") : null),
      h("div", { class: "tn-panel-manual-row" },
        stickerManualIn,
        h("button", {
          id: "tl-sticker-manual-btn",
          type: "button",
          class: "btn sm",
          onclick: function () {
            var sid = Number(String(state.stickerManualId || "").trim());
            if (!Number.isFinite(sid) || sid <= 0) {
              state.stickerErr = "ID sticker không hợp lệ.";
              draw();
              return;
            }
            clearMediaConflicts("sticker");
            state.composeSticker = { id: sid, cate_id: Number(state.stickerPackId) || 0, url: "" };
            state.composeStickerOpen = false;
            state.composeExpanded = true;
            state.stickerErr = "";
            state.composeErr = "";
            draw();
          },
        }, "Chọn")));
  }

  var tagPanel = null;
  if (state.composeTagOpen) {
    var allFriends = availableTagFriends();
    var tagListEl = h("div", { class: "tn-tag-list" }, renderTagListItems(allFriends));
    var tagSearchIn = h("input", {
      id: "tl-tag-search",
      type: "text",
      placeholder: "Tìm bạn để gắn thẻ…",
      value: state.tagQuery || "",
      oninput: function (e) {
        state.tagQuery = e.target.value;
        tagListEl.replaceChildren.apply(tagListEl, renderTagListItems(allFriends));
      },
    });
    tagSearchIn.value = state.tagQuery || "";
    var tagManualIn = h("input", {
      id: "tl-tag-manual-uid",
      type: "text",
      inputmode: "numeric",
      placeholder: "Hoặc nhập UID bạn bè…",
      value: state.tagManualUid || "",
      oninput: function (e) { state.tagManualUid = e.target.value; },
    });
    tagManualIn.value = state.tagManualUid || "";
    tagPanel = h("div", { class: "tn-tool-panel tn-tag-panel", role: "region", "aria-label": "Gắn thẻ bạn bè" },
      h("div", { class: "tn-tool-panel-head" },
        h("strong", {}, "Gắn thẻ bạn bè (" + state.composeTags.length + "/20)"),
        h("button", { type: "button", class: "tn-chip-x", onclick: function () { state.composeTagOpen = false; draw(); } }, "Xong")),
      state.friendsList.length > 0
        ? h("p", { class: "inote" }, "Từ danh bạ và người tương tác trong Nhật ký.")
        : (!state.friendsLoading
          ? h("p", { class: "inote" }, "Chưa tải được danh bạ — hiện người đã tương tác trong Nhật ký (hoặc nhập UID bên dưới).")
          : null),
      tagSearchIn,
      tagListEl,
      h("div", { class: "tn-panel-manual-row" },
        tagManualIn,
        h("button", {
          id: "tl-tag-manual-btn",
          type: "button",
          class: "btn sm",
          onclick: function () {
            var uidStr = String(state.tagManualUid || "").trim();
            var uidNum = Number(uidStr);
            if (!uidStr || !Number.isFinite(uidNum) || uidNum <= 0) {
              showToast("UID bạn bè không hợp lệ");
              return;
            }
            if (state.composeTags.some(function (t) { return String(t.uid) === String(uidNum); })) {
              state.tagManualUid = "";
              draw();
              return;
            }
            if (state.composeTags.length >= 20) {
              showToast("Tối đa 20 người mỗi bài viết");
              return;
            }
            state.composeTags = state.composeTags.concat([{ uid: String(uidNum), name: "UID " + uidNum, avt: "" }]);
            state.tagManualUid = "";
            draw();
          },
        }, "Thêm")));
  }

  var linkPanel = null;
  if (state.composeLinkOpen) {
    var linkUrlIn = h("input", {
      id: "tl-link-url",
      type: "url",
      placeholder: "https://…",
      value: state.composeLinkUrl || "",
      oninput: function (e) {
        state.composeLinkUrl = e.target.value;
        var submit = viewElement("tl-compose-submit");
        if (submit) submit.disabled = Boolean(state.composeBusy || !canSubmitPost());
      },
    });
    linkUrlIn.value = state.composeLinkUrl || "";
    var linkBtn = h("button", {
      id: "tl-link-preview-btn",
      type: "button",
      class: "btn sm primary",
      onclick: function () { fetchLinkPreview(); },
    }, state.composeLinkLoading ? "Đang tải…" : "Xem trước");
    linkBtn.disabled = Boolean(state.composeLinkLoading);
    linkPanel = h("div", { class: "tn-tool-panel tn-link-panel", role: "region", "aria-label": "Đính kèm liên kết" },
      h("div", { class: "tn-tool-panel-head" },
        h("strong", {}, "Chia sẻ liên kết"),
        h("button", { type: "button", class: "tn-chip-x", onclick: function () { state.composeLinkOpen = false; draw(); } }, "Đóng")),
      h("div", { class: "tn-panel-manual-row" }, linkUrlIn, linkBtn),
      state.composeLinkErr ? h("p", { class: "notice bad" }, window.RaloErrors.text(state.composeLinkErr)) : null);
  }

  var musicPanel = null;
  if (state.composeMusicOpen) {
    var musicSearchIn = h("input", {
      id: "tl-music-search",
      type: "text",
      placeholder: "Tìm tên bài hát hoặc ca sĩ…",
      value: state.musicQuery || "",
      oninput: function (e) { state.musicQuery = e.target.value; },
      onkeydown: function (e) {
        if (e.key === "Enter") {
          e.preventDefault();
          loadMusicList(state.musicQuery);
        }
      },
    });
    musicSearchIn.value = state.musicQuery || "";
    var musicManualIn = h("input", {
      id: "tl-music-manual-id",
      type: "text",
      placeholder: "Hoặc nhập ID bài hát…",
      value: state.musicManualId || "",
      oninput: function (e) { state.musicManualId = e.target.value; },
    });
    musicManualIn.value = state.musicManualId || "";
    var lyricCb = h("input", {
      id: "tl-music-lyric",
      type: "checkbox",
      onchange: function (e) {
        if (state.composeSong) {
          state.composeSong = Object.assign({}, state.composeSong, { enable_lyric: Boolean(e.target.checked) });
          draw();
        }
      },
    });
    lyricCb.checked = Boolean(state.composeSong && state.composeSong.enable_lyric);
    musicPanel = h("div", { class: "tn-tool-panel tn-music-panel", role: "region", "aria-label": "Chọn nhạc nền" },
      h("div", { class: "tn-tool-panel-head" },
        h("strong", {}, "Thêm nhạc"),
        h("button", { type: "button", class: "tn-chip-x", onclick: function () { state.composeMusicOpen = false; draw(); } }, "Đóng")),
      h("div", { class: "tn-panel-manual-row" },
        musicSearchIn,
        h("button", {
          id: "tl-music-search-btn",
          type: "button",
          class: "btn sm",
          onclick: function () { loadMusicList(state.musicQuery); },
        }, "Tìm")),
      state.musicLoading ? h("p", { class: "inote" }, "Đang tải nhạc…") : null,
      state.musicErr ? h("p", { class: "notice bad" }, window.RaloErrors.text(state.musicErr)) : null,
      state.musicList.length ? h("div", { class: "tn-music-list" },
        state.musicList.map(function (songItem) {
          var sid = String(songItem.id != null ? songItem.id : (songItem.song_id || ""));
          var sName = String(songItem.name || songItem.title || ("Bài #" + sid));
          var sArtist = String(songItem.artist || songItem.singer || "");
          var sThumb = String(songItem.thumb || songItem.cover || "");
          var sThumbProxied = timelineImgUrl(sThumb);
          return h("button", {
            type: "button",
            class: "tn-music-item" + (state.composeSong && state.composeSong.id === sid ? " is-active" : ""),
            "data-song-id": sid,
            onclick: function () {
              clearMusicConflicts();
              state.composeSong = {
                id: sid,
                name: sName,
                artist: sArtist,
                thumb: sThumb,
                enable_lyric: state.composeSong ? Boolean(state.composeSong.enable_lyric) : false,
              };
              state.composeMusicOpen = false;
              state.composeExpanded = true;
              state.composeErr = "";
              draw();
            },
          },
            sThumbProxied ? h("img", { class: "tn-music-thumb", src: sThumbProxied, alt: "", loading: "lazy", referrerpolicy: "no-referrer" }) : null,
            h("span", { class: "tn-music-meta" },
              h("strong", {}, sName),
              sArtist ? h("small", {}, sArtist) : null));
        })) : (!state.musicLoading && !state.musicErr ? h("p", { class: "inote" }, "Chưa có bài hát nào.") : null),
      h("label", { class: "tn-music-lyric-row", for: "tl-music-lyric" },
        lyricCb,
        h("span", {}, "Hiển thị lời bài hát")),
      h("div", { class: "tn-panel-manual-row" },
        musicManualIn,
        h("button", {
          id: "tl-music-manual-btn",
          type: "button",
          class: "btn sm",
          onclick: function () {
            var sid = String(state.musicManualId || "").trim();
            if (!sid) {
              state.musicErr = "Vui lòng nhập ID bài hát.";
              draw();
              return;
            }
            clearMusicConflicts();
            state.composeSong = {
              id: sid,
              name: "Bài hát #" + sid,
              artist: "",
              thumb: "",
              enable_lyric: Boolean(lyricCb.checked),
            };
            state.composeMusicOpen = false;
            state.composeExpanded = true;
            state.musicErr = "";
            state.composeErr = "";
            draw();
          },
        }, "Chọn")));
  }

  function tool(label, iconName, onclick, off, cls, idAttr) {
    return h("button", { id: idAttr || null, type: "button", class: "tn-tool" + (off ? " tn-off" : "") + (cls ? " " + cls : ""), "aria-disabled": off ? "true" : null, title: off ? label + " — chưa hỗ trợ" : label, onclick: onclick },
      tnIcon(iconName), h("span", {}, label));
  }

  var linkPreviewCard = null;
  if (state.composeLinkPreview) {
    var lp = state.composeLinkPreview;
    var lpThumb = timelineImgUrl(lp.thumb || lp.image || lp.thumbnail || "");
    var lpUrl = safeExternalHttpsUrl(lp.url || state.composeLinkUrl);
    linkPreviewCard = h("div", { class: "tn-link-preview-draft" },
      lpThumb ? h("img", { class: "tl-link-thumb", src: lpThumb, alt: "", loading: "lazy", referrerpolicy: "no-referrer" }) : null,
      h("div", { class: "tl-link-info" },
        lpUrl ? h("div", { class: "tl-link-domain" }, new URL(lpUrl).hostname) : null,
        h("div", { class: "tl-link-title" }, String(lp.title || lpUrl || "Liên kết")),
        lp.desc ? h("div", { class: "tl-link-desc" }, String(lp.desc)) : null),
      h("button", {
        type: "button",
        class: "tn-chip-x",
        onclick: function () {
          state.composeLinkPreview = null;
          state.composeLinkUrl = "";
          state.composeLinkErr = "";
          draw();
        },
      }, "Xoá liên kết"));
  }

  wrap.append(h("form", {
    class: "tl-composer tn-composer" + (state.composeExpanded ? " tn-expanded" : ""),
    onsubmit: function (e) {
      e.preventDefault();
      if (composeText && composeText.value !== undefined) state.composeText = composeText.value;
      if (privacySel && privacySel.value) state.composePrivacy = privacySel.value;
      submitPost();
    },
  },
    h("div", { class: "tn-compose-heading" },
      h("button", { type: "button", class: "tn-back", "aria-label": "Quay lại", onclick: function () { state.composeExpanded = false; state.composePrivOpen = false; state.composePrivPickerOpen = false; state.composeBgOpen = false; state.composeLocOpen = false; draw(); } }, "←"),
      h("button", { type: "button", class: "tn-priv-btn", "aria-haspopup": "dialog", onclick: function () { state.composePrivOpen = true; draw(); } },
        h("span", { class: "tn-priv-title" }, tnIcon(privCur.icon), h("strong", {}, privCur.title), tnIcon("down", "tn-caret")),
        h("span", { class: "tn-priv-sub" }, privCur.sub)),
      privacySel,
      hasBg && !hasConflictingMedia ? h("button", { type: "button", class: "tn-aa" + (state.composeBgOpen ? " on" : ""), "aria-pressed": String(Boolean(state.composeBgOpen)), "aria-label": "Nền chữ",
        onclick: function () { state.composeBgOpen = !state.composeBgOpen; draw(); } }, "Aa") : null,
      composeSubmitBtn),
    privSheet,
    h("div", { class: "tn-compose-body" },
      composeText,
      state.selectedFile && state.composePreview ? h("div", { class: "tn-selected-preview" },
        h("img", { src: state.composePreview, alt: "Ảnh đã chọn" })) : null,
      state.selectedFile ? h("div", { class: "tn-attach-row" },
        h("span", { class: "inote" }, state.selectedFile.name || "Ảnh đã chọn"),
        h("button", { type: "button", class: "tn-chip-x", onclick: function () { state.selectedFile = null; state.composePreview = ""; draw(); } }, "Xoá ảnh")) : null,
      state.selectedAlbumFiles && state.selectedAlbumFiles.length ? h("div", { class: "tn-album-strip" },
        state.selectedAlbumFiles.map(function (entry, idx) {
          return h("div", { class: "tn-album-thumb" },
            entry.preview
              ? h("img", { src: entry.preview, alt: "Ảnh " + (idx + 1) })
              : h("span", { class: "tn-album-placeholder" }, (entry.file && entry.file.name) || ("Ảnh " + (idx + 1))),
            h("button", {
              type: "button",
              class: "tn-album-rm",
              "aria-label": "Xoá ảnh " + (idx + 1),
              onclick: function () {
                state.selectedAlbumFiles = state.selectedAlbumFiles.filter(function (_, i) { return i !== idx; });
                draw();
              },
            }, "×"));
        })) : null,
      state.selectedVideo ? h("div", { class: "tn-video-preview" },
        state.selectedVideo.previewUrl ? h("video", { src: state.selectedVideo.previewUrl, controls: true, muted: true, playsinline: true }) : null,
        h("div", { class: "tn-attach-row" },
          h("span", { class: "inote" }, state.selectedVideo.name + " (" + state.selectedVideo.width + "×" + state.selectedVideo.height + ")"),
          h("button", { type: "button", class: "tn-chip-x", onclick: function () { revokeVideoPreviewUrl(state.selectedVideo); state.selectedVideo = null; draw(); } }, "Xoá video"))) : null,
      state.composeSticker ? h("div", { class: "tn-sticker-preview tn-attach-row" },
        timelineImgUrl(state.composeSticker.url)
          ? h("img", { class: "tn-sticker-img", src: timelineImgUrl(state.composeSticker.url), alt: "Sticker #" + state.composeSticker.id, referrerpolicy: "no-referrer" })
          : h("span", { class: "tn-sticker-badge" }, "Sticker #" + state.composeSticker.id),
        h("button", { type: "button", class: "tn-chip-x", onclick: function () { state.composeSticker = null; draw(); } }, "Xoá sticker")) : null,
      linkPreviewCard,
      state.composeSong ? h("div", { class: "tn-music-chip-wrap" },
        h("div", { class: "tn-attach-row tn-music-chip" },
          h("span", { class: "tn-song" }, "♪ " + state.composeSong.name + (state.composeSong.artist ? " — " + state.composeSong.artist : "")),
          h("button", { type: "button", class: "tn-chip-x", onclick: function () { state.composeSong = null; draw(); } }, "Bỏ nhạc")),
        !state.selectedFile && (!state.selectedAlbumFiles || !state.selectedAlbumFiles.length)
          ? h("p", { class: "inote tn-music-note" }, "Nhạc chỉ đính kèm được với Ảnh hoặc Album.")
          : null) : null,
      state.composeTags && state.composeTags.length ? h("div", { class: "tn-tag-chips tn-attach-row" },
        h("span", { class: "inote" }, "cùng với"),
        state.composeTags.map(function (t) {
          return h("span", { class: "tn-tag-chip" },
            h("span", {}, t.name),
            h("button", {
              type: "button",
              class: "tn-tag-chip-x",
              "aria-label": "Bỏ gắn thẻ " + t.name,
              onclick: function () {
                state.composeTags = state.composeTags.filter(function (x) { return String(x.uid) !== String(t.uid); });
                draw();
              },
            }, "×"));
        })) : null,
      loc ? h("div", { class: "tn-attach-row" },
        h("span", { class: "tn-loc-chip" }, tnIcon("pin"), " tại " + loc.name),
        h("button", { type: "button", class: "tn-chip-x", onclick: function () { state.composeLocation = null; draw(); } }, "Bỏ vị trí")) : null,
      locForm,
      stickerPanel,
      tagPanel,
      linkPanel,
      musicPanel),
    presets,
    h("div", { class: "tn-toolbar tl-compose-bar" },
      fileInput,
      videoInput,
      albumInput,
      h("label", { for: "tl-compose-file", class: "tn-tool tn-photo-chip", tabindex: "0", role: "button",
        onkeydown: function (e) { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); fileInput.click(); } }
      }, tnIcon("image"), h("span", {}, "Ảnh")),
      tool("Vị trí", "pin", function () {
        state.composeExpanded = true;
        state.composeLocOpen = !state.composeLocOpen;
        if (state.composeLocOpen && !state.composeLocPlaces.length && !state.composeLocLoading) requestDevicePlaces();
        else draw();
      }, false, "tn-tool-loc", "tl-tool-loc"),
      tool("Video", "video", function () { state.composeExpanded = true; videoInput.click(); }, false, "tn-tool-video", "tl-tool-video"),
      tool("Album", "album", function () { state.composeExpanded = true; albumInput.click(); }, false, "tn-tool-album", "tl-tool-album"),
      tool("Sticker", "smile", function () {
        state.composeExpanded = true;
        state.composeStickerOpen = !state.composeStickerOpen;
        if (state.composeStickerOpen && !state.stickerPacks.length && !state.stickerLoading) loadStickerPacks();
        else draw();
      }, false, "tn-tool-sticker", "tl-tool-sticker"),
      tool("Gắn thẻ", "tag", function () {
        state.composeExpanded = true;
        state.composeTagOpen = !state.composeTagOpen;
        if (state.composeTagOpen && !state.friendsList.length && !state.friendsLoading) loadFriends();
        else draw();
      }, false, "tn-tool-tag", "tl-tool-tag"),
      tool("Liên kết", "link", function () {
        state.composeExpanded = true;
        state.composeLinkOpen = !state.composeLinkOpen;
        draw();
      }, false, "tn-tool-link", "tl-tool-link"),
      tool("Nhạc", "music", function () {
        state.composeExpanded = true;
        state.composeMusicOpen = !state.composeMusicOpen;
        if (state.composeMusicOpen && !state.musicList.length && !state.musicLoading) loadMusicList("");
        else draw();
      }, false, "tn-tool-music", "tl-tool-music")),
    state.composeErr ? h("p", { class: "notice bad tn-compose-err" }, window.RaloErrors.text(state.composeErr)) : null));

  if (state.feedLoading && !state.posts.length) {
    wrap.append(h("div", { class: "card wide" }, h("p", { class: "inote" }, "Đang tải Tường nhà…")));
  } else if (state.feedErr && !state.posts.length) {
    wrap.append(h("div", { class: "card wide" },
      h("p", { class: "notice bad", style: "margin:0" }, window.RaloErrors.text(state.feedErr)),
      h("button", { type: "button", class: "btn sm", style: "margin-top:.5rem", onclick: function () { loadFeed(false); } }, "Thử lại")));
  } else if (!state.posts.length) {
    wrap.append(h("div", { class: "card wide" }, h("p", { class: "inote" }, "Chưa có bài viết nào trên Tường nhà.")));
  } else {
    if (state.feedErr) {
      wrap.append(h("p", { class: "notice bad" }, window.RaloErrors.text(state.feedErr)));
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
  if (ctx.loginHost && ctx.loginHost.isConnected === false) { stopSecurePolling(); return; }
  var page = ctx.loginHost || viewElement("timeline-page");
  if (!page) return;
  if (!state.statusLoaded && state.statusLoading) {
    page.replaceChildren(h("div", { class: "tl-wrap" },
      h("div", { class: "card wide" }, h("p", { class: "inote" }, "Đang tải Tường nhà…"))));
    return;
  }
  if (!state.status || !state.status.logged_in) {
    if (page.classList) page.classList.remove("tn-page");
    page.replaceChildren(renderLoginView());
    return;
  }
  page.replaceChildren(renderLoggedInView());
  if (page.classList) page.classList.add("tn-page");
  drawNotificationStrip();
  setupInlineVideos(page);
}

function init(nextCtx) {
  if (nextCtx && typeof nextCtx === "object") {
    for (var k in nextCtx) {
      if (Object.prototype.hasOwnProperty.call(nextCtx, k) && nextCtx[k] !== undefined) {
        ctx[k] = nextCtx[k];
      }
    }
  }
  if (!ctx.loginHost && !visibilityBound && typeof document !== "undefined" && typeof document.addEventListener === "function") {
    document.addEventListener("visibilitychange", onVisibilityChange);
    visibilityBound = true;
  }
}

function render(force) {
  if (ctx.loginHost) { state.statusLoaded = true; draw(); return Promise.resolve(); }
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
  cancelReactTimers();
  revokeVideoPreviewUrl(state.selectedVideo);
  reactSuppressClickFid = "";
  reactSuppressClickUntil = 0;
  stateGen++;
  feedSeq++;
  closeMediaViewer();
  closePostModal();
  state = makeInitialState();
  resetContactsCache();
  var page = ctx.loginHost || viewElement("timeline-page");
  if (page) page.replaceChildren();
  updateSubHeader();
}

return {
  init: init,
  setHooks: init,
  render: render,
  refresh: refresh,
  loadFeed: loadFeed,
  loadNotifications: loadNotifications,
  onSseNotification: onSseNotification,
  onLeave: function () { stopSecurePolling(); cancelReactTimers(); reactSuppressClickFid = ""; reactSuppressClickUntil = 0; closeMediaViewer(); closePostModal(); pauseInlineVideos(); },
  reset: reset,
  openPostModal: openPostModal,
  closePostModal: closePostModal,
  timelineImgUrl: timelineImgUrl,
  timelineVideoUrl: timelineVideoUrl,
  safeExternalHttpsUrl: safeExternalHttpsUrl,
  safeQrImageUrl: safeQrImageUrl,
  argbToCss: argbToCss,
  getState: function () { return state; },
};
}
window.RaloTimeline = createRaloMobileView();
window.RaloTimeline.createLogin = function (options) {
  const view = createRaloMobileView();
  view.init(options);
  view.render();
  return view;
};
