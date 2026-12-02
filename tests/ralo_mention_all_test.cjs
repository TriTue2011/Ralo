// Thẻ cả nhóm «@All» + chú thích ảnh có @ (app.js). Căn cứ giao thức: zca-js
// dùng uid="-1", type=1 và mentionInfo là JSON chuỗi trên đường gửi ảnh nhóm.
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

const src = fs.readFileSync(path.join(__dirname, "..", "static", "zalo", "app.js"), "utf8");
const slice = (from, to) => { const a = src.indexOf(from), b = src.indexOf(to, a); assert.ok(a >= 0 && b > a, "không thấy đoạn " + from); return src.slice(a, b); };

const members = [{ id: "1", n: "Lee Dzung" }, { id: "2", n: "Lan" }];
const helpers = new Function("groupMembers", "displayName",
  slice("function prepareMentionsForSend(", "function autosize()") + slice("function autoMentions(", "function pickMention(") +
  slice("const ALL_MENTION = ", "function updateMentions(") + "; return { prepareMentionsForSend, autoMentions, ALL_MENTION };")(() => members, (m) => m.n);

function sendFilesEnv(failCaption = false) {
  const forms = [], raws = [], notices = [], S = { cur: { type: "group", id: "g1" } };
  const stubs = {
    S, toast() {}, $: () => ({ hidden: true }), setNotice: (text) => notices.push(text), isVideoFile: (f) => /^video\//.test(f.type), imageDims: async () => ({ w: 10, h: 10 }),
    PHOTO: /^image\/(jpeg|png|webp)$/, VIDEO_EXT: /\.(mp4|mov)$/i, FormData, URL,
    apiForm: async (url, form) => { forms.push({ url, form }); return { message: null }; },
    sendRaw: async (text, extra) => { raws.push({ text, extra }); if (failCaption) notices.push("Lỗi gửi tin: fake"); return !failCaption; },
    touchConv() {}, mergeMsgs() {}, setStickBottom() {}, renderMsgs() {}, renderList() {}, isActivelyViewingBottom: () => false, flushPendingSeen() {},
  };
  const fn = new Function(...Object.keys(stubs), slice("async function sendFiles(", "let recStarting") + "; return sendFiles;")(...Object.values(stubs));
  return { sendFiles: fn, forms, raws, notices };
}
const png = (n = "a.png") => new File([new Uint8Array([1, 2, 3])], n, { type: "image/png" });
const mp4 = () => new File([new Uint8Array([1, 2, 3])], "v.mp4", { type: "video/mp4" });
const ALL_AT_3 = [{ uid: "-1", name: "All", pos: 3, len: 4 }];   // «😀 @All cap nhat»: 😀 = 2 đơn vị UTF-16 ⇒ pos 3

test("thẻ cả nhóm là «@All» (không phải «@Tất cả»), uid -1", () => {
  assert.deepEqual({ ...helpers.ALL_MENTION }, { id: "-1", name: "All" });
  assert.ok(!/uid: "-1", name: "Tất cả"/.test(src), "mentionCandidates không còn «Tất cả»");
  assert.ok(/uid: "-1", name: "All"/.test(src));
});

test("chèn @All: pos/len theo UTF-16 (emoji + tiếng Việt), len gồm «@»", () => {
  const text = "😀 Ch\u00e0o @All c\u1eadp nh\u1eadt";
  const byName = helpers.autoMentions(text, [{ uid: "-1", name: "All" }]);
  assert.deepEqual(byName, [{ uid: "-1", name: "All", pos: 8, len: 4 }]);
  assert.equal(text.slice(byName[0].pos, byName[0].pos + byName[0].len), "@All");
  const typed = helpers.autoMentions("😀 @All c\u1eadp nh\u1eadt", []);
  assert.deepEqual(typed, [{ uid: "-1", name: "All", pos: 3, len: 4 }], "gõ trực tiếp @All cũng phải gửi mentionInfo");
  assert.deepEqual(helpers.autoMentions("@Alligator a@All.vn", []), [], "không gắn thẻ nhầm một phần tên/email");
  // từ chip: pos/len có sẵn, bỏ khoảng trắng đầu khi trim ⇒ dịch pos đúng
  const { text: sent, mentions } = helpers.prepareMentionsForSend("  " + text + "  ", [{ uid: "-1", name: "All", pos: 10, len: 4 }], true);
  assert.equal(sent, text);
  assert.deepEqual(mentions, [{ uid: "-1", name: "All", pos: 8, len: 4 }]);
  assert.equal(sent.slice(mentions[0].pos, mentions[0].pos + mentions[0].len), "@All");
  // «@Tất cả» gõ tay không còn là thẻ cả nhóm
  assert.deepEqual(helpers.autoMentions("@T\u1ea5t c\u1ea3 m\u1ecdi ng\u01b0\u1eddi", []), []);
});

test("ảnh đơn + chú thích có @All: form gửi desc + mentions {uid,pos,len} (backend ⇒ mentionInfo type 1)", async () => {
  const env = sendFilesEnv();
  await env.sendFiles([png()], "😀 @All cap nhat", ALL_AT_3);
  assert.equal(env.forms.length, 1);
  const f = env.forms[0].form;
  assert.equal(f.get("desc"), "😀 @All cap nhat");
  assert.equal(f.get("kind"), "photo");
  assert.deepEqual(JSON.parse(f.get("mentions")), [{ uid: "-1", pos: 3, len: 4 }]);
  assert.equal(env.raws.length, 0, "chú thích đi cùng ảnh, không gửi tin chữ riêng");
});

test("ảnh đơn không có @ ⇒ không gửi trường mentions", async () => {
  const env = sendFilesEnv();
  await env.sendFiles([png()], "chu thich", []);
  assert.equal(env.forms[0].form.get("desc"), "chu thich");
  assert.equal(env.forms[0].form.has("mentions"), false);
  await env.sendFiles([png()], "khong mentions tham so");
  assert.equal(env.forms[1].form.has("mentions"), false);
});

test("nhiều ảnh: chú thích thành tin chữ riêng KÈM mentions (thẻ thật)", async () => {
  const env = sendFilesEnv();
  await env.sendFiles([png("1.png"), png("2.png")], "😀 @All cap nhat", ALL_AT_3);
  assert.equal(env.forms.length, 2);
  for (const { form } of env.forms) { assert.equal(form.has("desc"), false); assert.equal(form.has("mentions"), false); }
  assert.deepEqual(env.raws, [{ text: "😀 @All cap nhat", extra: { mentions: [{ uid: "-1", pos: 3, len: 4 }] } }]);
});

test("video đơn: có @ ⇒ chú thích thành tin chữ riêng kèm mentions; không có @ ⇒ desc như cũ", async () => {
  const env = sendFilesEnv();
  await env.sendFiles([mp4()], "😀 @All cap nhat", ALL_AT_3);
  assert.equal(env.forms[0].form.has("desc"), false);
  assert.equal(env.forms[0].form.has("mentions"), false);
  assert.deepEqual(env.raws, [{ text: "😀 @All cap nhat", extra: { mentions: [{ uid: "-1", pos: 3, len: 4 }] } }]);
  const env2 = sendFilesEnv();
  await env2.sendFiles([mp4()], "chu thich video", []);
  assert.equal(env2.forms[0].form.get("desc"), "chu thich video");
  assert.equal(env2.raws.length, 0);
});

test("gửi tệp thành công nhưng chú thích @ thất bại: giữ thông báo lỗi để người dùng biết thẻ chưa gửi", async () => {
  const env = sendFilesEnv(true);
  await env.sendFiles([mp4()], "😀 @All cap nhat", ALL_AT_3);
  assert.equal(env.forms.length, 1);
  assert.equal(env.notices.at(-1), "Lỗi gửi tin: fake");
});

test("tệp thường + chú thích không @: tin chữ riêng không có mentions (như cũ)", async () => {
  const env = sendFilesEnv();
  const file = new File([new Uint8Array([1])], "a.txt", { type: "text/plain" });
  await env.sendFiles([file], "ghi chu", []);
  assert.deepEqual(env.raws, [{ text: "ghi chu", extra: null }]);
  const tagged = sendFilesEnv();
  await tagged.sendFiles([file], "😀 @All cap nhat", ALL_AT_3);
  assert.equal(tagged.forms[0].form.has("desc"), false);
  assert.deepEqual(tagged.raws, [{ text: "😀 @All cap nhat", extra: { mentions: [{ uid: "-1", pos: 3, len: 4 }] } }]);
});

test("tin nhận từ điện thoại «@All» (uid -1, type 1) vẫn tô thẻ đúng đoạn @All (UTF-16), bấm không mở hội thoại", () => {
  const frag = { kids: [], appendChild(c) { this.kids.push(c); } };
  const doc = { createDocumentFragment: () => frag, createTextNode: (t) => ({ text: t }) };
  const hh = (tag, props, ...kids) => ({ tag, props, kids });
  const URL_RE = /(https?:\/\/[^\s<>"\x27]+)/g;
  const opened = [];
  const linkify = new Function("document", "h", "URL_RE", "openMentionThread",
    slice("function linkify(", "// ---- Lightbox") + "; return linkify;")(doc, hh, URL_RE, (u) => opened.push(u));
  linkify("😀 @All c\u1eadp nh\u1eadt", [{ uid: "-1", pos: 3, len: 4, type: 1 }]);
  assert.equal(frag.kids.length, 3);
  assert.equal(frag.kids[0].text, "😀 ");
  assert.equal(frag.kids[1].tag, "button");
  assert.equal(frag.kids[1].props.class, "mention");
  assert.deepEqual(frag.kids[1].kids, ["@All"]);
  assert.equal(frag.kids[2].text, " c\u1eadp nh\u1eadt");
  frag.kids[1].props.onclick();
  assert.deepEqual(opened, ["-1"]);   // openMentionThread tự bỏ qua uid -1 (không có hội thoại để mở)
  assert.ok(/function openMentionThread\(uid, name\) \{\s*if \(uid === "-1"\) return;/.test(src));
});
