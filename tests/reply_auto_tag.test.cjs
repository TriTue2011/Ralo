// replyAutoTag (app.js): trả lời tin người khác trong NHÓM tự gắn «@Tên » vào đầu ô soạn; 1-1 và tin của mình thì không (chủ máy 28/11).
const test = require("node:test"), assert = require("node:assert"), fs = require("fs"), path = require("path");
const src = fs.readFileSync(path.join(__dirname, "..", "static", "zalo", "app.js"), "utf8");
const body = src.slice(src.indexOf("function replyAutoTag("), src.indexOf("function setReply("));
function make(curType) {
  const ed = { kids: [], classList: { removed: [], remove(c) { this.removed.push(c); } },
    get textContent() { return this.kids.map((k) => k.data ?? k.textContent ?? "").join(""); },
    get firstChild() { return this.kids[0] || null; },
    insertBefore(node, ref) { const i = ref ? this.kids.indexOf(ref) : this.kids.length; this.kids.splice(i < 0 ? this.kids.length : i, 0, node); } };
  const S = { cur: { type: curType, id: "g1" }, uid: "me", mentions: [] };
  const document = {
    createTextNode: (data) => ({ nodeType: 3, data }),
    createElement: (tag) => {
      const attrs = {};
      return {
        nodeType: 1,
        tagName: String(tag).toUpperCase(),
        attrs,
        className: "",
        textContent: "",
        setAttribute(k, v) { attrs[k] = String(v); if (k === "class") this.className = attrs[k]; },
        getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : (k === "class" && this.className ? this.className : null); },
      };
    },
    createRange: () => { throw new Error("không có"); },
  };
  const fn = new Function("S", "$", "document", "window", "autosize", body + "; return replyAutoTag;")(S, () => ed, document, {}, () => {});
  return { fn, ed, S };
}
test("nhóm: trả lời tin người khác gắn @Tên đầu ô soạn + thẻ nhắc", () => {
  const { fn, ed, S } = make("group");
  fn({ sender_id: "u7", sender_name: "Dũng" });
  const chip = ed.firstChild;
  assert.ok(chip && chip.nodeType === 1 && chip.tagName === "SPAN");
  assert.strictEqual(chip.className, "mention-tag");
  assert.strictEqual(chip.getAttribute("contenteditable"), "false");
  assert.strictEqual(chip.getAttribute("data-uid"), "u7");
  assert.strictEqual(chip.textContent, "@Dũng");
  assert.strictEqual(ed.kids[1].data, " ");
  assert.strictEqual(ed.textContent, "@Dũng ");
  assert.deepStrictEqual(S.mentions, [{ uid: "u7", name: "Dũng" }]);
  fn({ sender_id: "u7", sender_name: "Dũng" });            // bấm trả lời lại: không gắn trùng
  assert.strictEqual(ed.kids.length, 2);
  assert.strictEqual(ed.textContent, "@Dũng ");
  assert.strictEqual(S.mentions.length, 1);
});
test("1-1: không gắn", () => { const { fn, ed, S } = make("user"); fn({ sender_id: "u7", sender_name: "Dũng" }); assert.strictEqual(ed.kids.length, 0); assert.strictEqual(ed.textContent, ""); assert.strictEqual(S.mentions.length, 0); });
test("tin của chính mình: không gắn", () => {
  const { fn, ed, S } = make("group"); fn({ _out: true, sender_id: "me", sender_name: "Tôi" }); fn({ sender_id: "me", sender_name: "Tôi" });
  assert.strictEqual(ed.kids.length, 0);
  assert.strictEqual(ed.textContent, "");
  assert.strictEqual(S.mentions.length, 0);
});
