// Nền emoji (kiểu «chủ đề emoji» của Telegram): trình duyệt chấp nhận/từ chối ĐÚNG như Rust (cùng bảng ca), CSS an toàn, không cần trình duyệt.
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const test = require("node:test");
const root = `${__dirname}/..`;
require(`${root}/static/zalo/wallpaper.js`);
const W = globalThis.Wallpaper, cases = JSON.parse(readFileSync(`${root}/tests/contract/wallpaper-emoji-cases.json`, "utf8"));

test("WALLPAPER-EMOJI: bảng ca chung với Rust", () => {
  for (const e of cases.valid) assert.deepEqual(W.normalize({ kind: "emoji", emoji: e, color: "#E8F0FE" }), { kind: "emoji", emoji: e, color: "#e8f0fe" }, JSON.stringify(e));
  for (const e of cases.invalid) assert.equal(W.normalize({ kind: "emoji", emoji: e, color: "#e8f0fe" }), null, JSON.stringify(e));
  assert.equal(W.normalize({ kind: "emoji", emoji: "🐥", color: "red" }), null);
  for (const e of W.EMOJI) assert.ok(W.emojiOk(e), "mọi biểu tượng trong hộp chọn phải hợp lệ: " + e);
});

test("WALLPAPER-EMOJI: CSS có lớp lát biểu tượng trên nền màu, SVG đã mã hoá, không lọt ký tự phá CSS", () => {
  const st = W.style({ kind: "emoji", emoji: "🐥", color: "#e8f0fe" }, (f) => f);
  assert.match(st.background, /^url\("data:image\/svg\+xml;utf8,[^"]+"\) 0 0 \/ 72px 72px repeat, #e8f0fe$/);
  const svg = decodeURIComponent(st.background.match(/utf8,([^"]+)"/)[1]);
  assert.equal((svg.match(/🐥/g) || []).length, 2, "hai biểu tượng so le mỗi ô lát");
  assert.ok(!/[<>]\s*script/i.test(svg));
  assert.equal(W.resolve({ default: { kind: "emoji", emoji: "⛄", color: "#ffffff" } }, "user", "1").kind, "emoji", "resolve nhận nền emoji làm mặc định");
});

test("WALLPAPER-TILE: nhận đúng tên tệp gói ngoài, từ chối tên lạ; CSS lát ảnh dùng đường dẫn gói", () => {
  for (const f of ["bg_01.png", "a-b_c.JPG".toLowerCase(), "x.webp", "y.jpeg"]) assert.deepEqual(W.normalize({ kind: "tile", file: f }), { kind: "tile", file: f }, f);
  for (const f of ["", "../a.png", "a/b.png", "a.gif", "a b.png", "a.png.exe", "x".repeat(41) + ".png", undefined]) assert.equal(W.normalize({ kind: "tile", file: f }), null, String(f));
  W.setPackUrl((f) => "/pack/" + f);
  const st = W.style({ kind: "tile", file: "bg_05.png" }, (f) => f);
  assert.equal(st.background, 'url("/pack/bg_05.png") 0 0 / auto repeat, #f3f4f6');
  assert.equal(W.resolve({ default: { kind: "tile", file: "bg_05.png" } }, "user", "1").kind, "tile");
});
