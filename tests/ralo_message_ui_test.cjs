"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const vm = require("node:vm");
const path = require("node:path");
const read = p => fs.readFileSync(path.join(__dirname, "..", p), "utf8");
const src = read("static/zalo/app.js");
const css = read("static/zalo/app.css");
function renderer() {
  const window = {};
  vm.runInNewContext(read("static/zalo/emoji-data.js"), { window });
  const document = {
    createDocumentFragment: () => ({ children: [], appendChild(n) { this.children.push(n); } }),
    createTextNode: text => ({ text }),
  };
  const h = (tag, attrs, ...children) => ({ tag, attrs, children });
  return vm.runInNewContext(
    src.slice(src.indexOf("function linkify("), src.indexOf("// ---- Lightbox")) + "; linkify;",
    { window, document, h, URL_RE: /(https?:\/\/[^\s<>"']+)/g, openMentionThread() {} });
}
test("renderer chung tin đến/đi đổi mã PC, ưu tiên mã dài", () => {
  const linkify = renderer();
  for (const code of [":v", ":))", ":-o", ";-a", "/-beer", "/-rose", "/-showlove", ":D", ":-|", ":+", ";8", ":copyright:"]) {
    const nodes = linkify("Chào " + code).children;
    const img = nodes.find(n => n.tag === "img");
    assert.ok(img, code); assert.equal(img.attrs.alt, code);
    assert.match(img.attrs.src, /^\/ui\/zalo-pc\/emoji-64\/row-\d+-column-\d+\.png$/);
    assert.ok(fs.existsSync(path.join(__dirname, "..", "static/zalo", img.attrs.src.slice(4))));
  }
});
test("giờ dạng 15:38 không bị đổi «:3» thành biểu tượng; mã đứng riêng vẫn đổi (05/12)", () => {
  const linkify = renderer();
  const imgs = text => linkify(text).children.filter(n => n.tag === "img").map(n => n.attrs.alt);
  const plain = text => linkify(text).children.map(n => n.text || "").join("");
  for (const t of ["vợ của anh: 06:36, 07:29, 09:01", "anh Việt: 08:58, 15:38, 17:53, 19:36", "giờ 9:30", ":3abc"]) {
    assert.deepEqual(imgs(t), [], t);
    assert.equal(plain(t), t, t);
  }
  assert.deepEqual(imgs("vui :3 nhé"), [":3"]);
  assert.deepEqual(imgs("haha:v"), [":v"]);
  assert.deepEqual(imgs(":D:D"), [":D", ":D"]);
});
test("emoji không thay URL, inline/fenced code, @tag; không thêm mã ngoài PC", () => {
  const linkify = renderer();
  const text = "https://example.invalid/:v `:v` ```\n:))\n``` @Shop :v :not-zalo:";
  const pos = text.indexOf("@Shop");
  const nodes = linkify(text, [{ uid: "fake", pos, len: 8 }]).children;
  assert.equal(nodes.filter(n => n.tag === "img").length, 0);
  assert.equal(nodes.find(n => n.tag === "a").attrs.href, "https://example.invalid/:v");
  assert.equal(nodes.find(n => n.tag === "button").children[0], "@Shop :v");
  assert.ok(nodes.filter(n => n.text).map(n => n.text).join("").includes(":not-zalo:"));
});
test("thanh thao tác dưới tin có khoảng chừa ổn định và giữ hover/focus", () => {
  assert.match(css, /\.mcol\s*\{[^}]*position:\s*relative[^}]*padding-bottom:\s*2\.75rem/);
  assert.match(css, /\.macts\s*\{[^}]*position:\s*absolute;[^}]*top:\s*calc\(100% - 2\.75rem\)/);
  assert.doesNotMatch(css, /\.macts\s*\{[^}]*top:\s*-/);
  assert.match(css, /\.msg\.in \.macts\s*\{\s*left:\s*0/);
  assert.match(css, /\.msg:hover \.macts, \.msg\.acts \.macts, \.mcol:focus-within \.macts/);
});
test("tag tin đi có nền chip và cặp màu tương phản theo chủ đề", () => {
  assert.match(css, /\.msg\.out \.bub \.mention\s*\{[^}]*color:\s*var\(--u-mention,\s*var\(--mention-out-fg\)\)[^}]*background:\s*var\(--surface\)/);
});


test("mọi mã triển khai đều trỏ đến ảnh sẵn có và không chứa alias tự thêm", () => {
  const window = {};
  vm.runInNewContext(read("static/zalo/emoji-data.js"), { window });
  for (const [code, tile] of Object.entries(window.EmojiData.pcShortcodes)) {
    if (!/^\d+-\d+$/.test(tile)) continue;
    const [row, column] = tile.split("-");
    assert.ok(fs.existsSync(path.join(__dirname, "..", `static/zalo/zalo-pc/emoji-64/row-${row}-column-${column}.png`)), code);
  }
  assert.equal(window.EmojiData.pcShortcodes[":HANCLAP"], undefined);
});


test("đủ 1636 mã PC; renderer dùng ảnh hoặc Unicode PC khi không có ô ảnh", () => {
  const pc = JSON.parse(read("static/zalo/zalo-pc/emoji-data.json"));
  const window = {};
  vm.runInNewContext(read("static/zalo/emoji-data.js"), { window });
  assert.deepEqual(Object.keys(window.EmojiData.pcShortcodes).sort(), Object.keys(pc).sort());
  const linkify = renderer();
  for (const [code, canonical] of Object.entries(pc)) {
    const nodes = linkify(code).children;
    const tile = window.EmojiData.pcShortcodes[code];
    if (/^\d+-\d+$/.test(tile)) {
      assert.equal(nodes.length, 1, code);
      assert.equal(nodes[0].tag, "img", code);
      assert.equal(nodes[0].attrs.alt, code);
      const [row, col] = tile.split("-");
      assert.equal(nodes[0].attrs.src, `/ui/zalo-pc/emoji-64/row-${row}-column-${col}.png`);
    } else {
      assert.equal(nodes.map(n => n.text || "").join(""), canonical, code);
      assert.equal(nodes.some(n => n.tag === "img"), false, code);
    }
  }
});

test("nhận nguyên shortcode trước khi tra ảnh, không ăn tiền tố mã lạ", () => {
  const linkify = renderer();
  for (const code of [":black_heart:", ":banana_unknown:"]) {
    const nodes = linkify(code).children;
    assert.equal(nodes.some(n => n.tag === "img"), false, code);
    assert.equal(nodes.map(n => n.text || "").join(""), code === ":black_heart:" ? "🖤" : code);
  }
});

test("bảo vệ URL www và code trên toàn tin trước metadata mention", () => {
  const linkify = renderer();
  for (const text of ["www.example.org/:v", "`@An :v`", "```\n@An :v\n```", "https://example.org/@An/:v", "www.example.org/@An/:v"]) {
    const pos = text.indexOf("@An");
    const nodes = linkify(text, pos < 0 ? [] : [{ uid: "fake", pos, len: 3 }]).children;
    assert.equal(nodes.some(n => n.tag === "img"), false, text);
    assert.equal(nodes.some(n => n.tag === "button"), false, text);
    assert.equal(nodes.map(n => n.text || n.children.join("")).join(""), text);
  }
  assert.equal(linkify("www.example.org/:v :v").children.filter(n => n.tag === "img").length, 1);
});


test("hai mã PC liền nhau vẫn thành hai ảnh, không nuốt :D:", () => {
  const linkify = renderer();
  for (const codes of [[":D", ":D"], [":D", ":v"], [":v", ":D"], [":D", ":D", ":D"]]) {
    const nodes = linkify(codes.join("")).children;
    assert.deepEqual(Array.from(nodes, n => n.tag), codes.map(() => "img"));
    assert.deepEqual(Array.from(nodes, n => n.attrs.alt), codes);
  }
  const nodes = linkify(":black_heart::D :banana_unknown:").children;
  assert.equal(nodes.filter(n => n.tag === "img").length, 1);
  assert.equal(nodes.find(n => n.tag === "img").attrs.alt, ":D");
  assert.equal(nodes.map(n => n.text || "").join(""), "🖤 :banana_unknown:");
});

test("tag bao trọn URL giữ nút và nguyên tên chứa emoji", () => {
  const linkify = renderer();
  for (const url of ["www.example.org", "https://example.org/:v"]) {
    const label = "@Shop :v " + url;
    const nodes = linkify("Chào " + label + " :v", [{ uid: "fake", pos: 5, len: label.length }]).children;
    const button = nodes.find(n => n.tag === "button");
    assert.ok(button, label);
    assert.equal(button.attrs.class, "mention");
    assert.equal(button.children[0], label);
    assert.equal(nodes.filter(n => n.tag === "a").length, 0);
    assert.equal(nodes.filter(n => n.tag === "img").length, 1, "chỉ đổi emoji ngoài tag");
  }
});

test("biên metadata tag ưu tiên URL trong tên khi dấu câu đứng ngay sau tag", () => {
  const linkify = renderer();
  for (const url of ["www.example.org", "https://example.org/:v"]) {
    for (const prefix of ["", "Chào "]) {
      for (const suffix of [", chào", ". chào", "! chào", "? chào", "; chào", ") chào"]) {
        const label = "@Shop :v " + url;
        const text = prefix + label + suffix + " :v";
        const nodes = linkify(text, [{ uid: "fake", pos: prefix.length, len: label.length }]).children;
        const buttons = nodes.filter(n => n.tag === "button");
        assert.equal(buttons.length, 1, text);
        assert.equal(buttons[0].attrs.class, "mention");
        assert.equal(buttons[0].children[0], label);
        assert.equal(nodes.filter(n => n.tag === "a").length, 0, text);
        assert.equal(nodes.filter(n => n.tag === "img").length, 1, text);
        assert.equal(nodes.find(n => n.tag === "img").attrs.alt, ":v");
        assert.equal(nodes.map(n => n.text || (n.tag === "img" ? n.attrs.alt : n.children[0])).join(""), text);
      }
    }
  }
});
