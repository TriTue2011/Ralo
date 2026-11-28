// Địa chỉ ảnh/video/tệp/hình nền gán thẳng vào <img>/<video>/<a> phải mang ?account= của phiên — thiếu thì máy chủ dùng
// tài khoản MẶC ĐỊNH và tab đang xem tài khoản khác nhận 404 (đo 26/11: cùng tin, account …2936 → 200, …1393 → 404).
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const src = fs.readFileSync(`${__dirname}/../static/zalo/app.js`, "utf8");
const pick = (name) => { const m = src.match(new RegExp(`^const ${name} = .*$`, "m")); assert.ok(m, `không thấy ${name}`); return m[0]; };

test("URL xem/tải tệp và hình nền luôn ghim tài khoản đang xem", () => {
  const code = [pick("withAcct"), pick("wpUrl"), pick("wpPackUrl"), pick("downloadUrl"), pick("viewUrl"),
    "return { withAcct, wpUrl, wpPackUrl, downloadUrl, viewUrl };"].join("\n");
  const S = { uid: "9100000000000002936", cur: { id: "7953696368991176113" } };
  const f = new Function("S", "window", "typeParam", code)(S, {}, () => "group");
  const m = { _id: "8525783246079" };
  for (const url of [f.viewUrl(m), f.viewUrl(m, true), f.downloadUrl(m), f.wpUrl("a.jpg"), f.wpPackUrl("p.jpg")]) {
    assert.match(url, /[?&]account=9100000000000002936(&|$)/, url);
  }
  assert.equal(f.withAcct("/api/x?account=1"), "/api/x?account=1");   // không gắn hai lần
  S.uid = ""; assert.equal(f.withAcct("/api/x"), "/api/x");            // chưa boot: để nguyên
});
