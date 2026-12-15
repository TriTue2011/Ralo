// albumBody: album KHÔNG có chú thích không được hiện chữ «null» (28/11: wrap.append(x, null) chèn text "null").
const test = require("node:test"), assert = require("node:assert"), fs = require("fs"), path = require("path");
const src = fs.readFileSync(path.join(__dirname, "..", "static", "zalo", "app.js"), "utf8");
const i = src.indexOf("function albumBody("), body = src.slice(i, src.indexOf("\n}\n", i) + 3);
test("album không chú thích ⇒ không có chữ null; có chú thích ⇒ có", () => {
  for (const [text, want] of [["", false], ["Ktpm", true]]) {
    const appended = [];
    const wrap = { append: (...k) => appended.push(...k) };
    const h = (tag, props, ...kids) => (tag === "div" && props && props.class === "photo-cap" ? { cap: kids[0] } : (tag === "div" && Object.keys(props || {}).length === 0 ? wrap : { tag }));
    const m = { _id: "1", _album: { gid: "g", idx: 0 }, text, file_name: "a.jpg" };
    const S = { msgs: [m], deleted: new Set(), recalled: new Set() };
    const albumMates = (gid) => S.msgs.filter((x) => x._album && x._album.gid === gid);
    const fn = new Function("S", "h", "safeUrl", "photoSrc", "localSrc", "msgHasThread", "viewUrl", "attachMediaViewRetry", "openPhotoFromClick", "msgThreadIsCur", "albumMates", body + "; return albumBody;")(
      S, h, () => "", () => "", () => "", () => false, () => "", () => {}, () => {}, () => true, albumMates);
    fn(m);
    assert.ok(!appended.some((x) => x === null || x === "null"), "không được append null");
    assert.strictEqual(appended.some((x) => x && x.cap === "Ktpm"), want);
  }
});
