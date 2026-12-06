// Chủ đề giao diện: ba nơi phải khớp nhau (look.js ↔ store.rs ↔ app.css) và chữ phải đọc được (WCAG AA ≥ 4,5:1). Không cần trình duyệt.
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const test = require("node:test");
const root = `${__dirname}/..`;
const look = readFileSync(`${root}/static/zalo/look.js`, "utf8"), store = readFileSync(`${root}/src/store.rs`, "utf8"), css = readFileSync(`${root}/static/zalo/app.css`, "utf8");
const jsThemes = [...look.match(/theme: \[(.*?)\]\],?\n/s)[1].matchAll(/\["([a-z]+)",/g)].map((m) => m[1]);
const rsThemes = [...store.match(/\("theme", &\[(.*?)\]\)/)[1].matchAll(/"([a-z]+)"/g)].map((m) => m[1]);
const lum = (hex) => { const [r, g, b] = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255).map((c) => (c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4)); return 0.2126 * r + 0.7152 * g + 0.0722 * b; };
const ratio = (a, b) => { const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p); return (x + 0.05) / (y + 0.05); };

test("THEMES: danh sách ở trình duyệt, máy chủ và CSS khớp nhau", () => {
  assert.ok(jsThemes.length >= 10, "đọc được danh sách chủ đề từ look.js: " + jsThemes);
  assert.deepEqual(rsThemes, jsThemes, "src/store.rs phải cho phép đúng các chủ đề mà look.js đưa ra (lệch ⇒ chọn được nhưng không lưu được)");
  for (const t of jsThemes.filter((t) => !["auto", "light"].includes(t))) assert.ok(css.includes(`:root[data-theme="${t}"] {`), `app.css thiếu khối màu cho chủ đề «${t}»`);
});

test("THEMES: chủ đề thêm mới có đủ biến màu và chữ đạt WCAG AA", () => {
  const need = ["bg", "surface", "surface-2", "hover", "line", "text", "muted", "accent", "accent-ink", "accent-soft", "rail-bg", "hdr-a", "hdr-b", "chat-bg", "bubble-out", "bubble-in", "bubble-out-ink"];
  for (const t of ["sepia", "forest", "amoled", "rose", "ocean", "workspace"]) {
    const block = css.match(new RegExp(`:root\\[data-theme="${t}"\\] \\{([^}]*)\\}`))[1], v = Object.fromEntries([...block.matchAll(/--([a-z0-9-]+):\s*(#[0-9a-fA-F]{6})/g)].map((m) => [m[1], m[2]]));
    for (const k of need) assert.ok(v[k], `${t}: thiếu --${k}`);
    for (const [name, fg, bg] of [["chữ/nền", "text", "bg"], ["chữ/mặt", "text", "surface"], ["chữ/bong bóng nhận", "text", "bubble-in"], ["chữ/bong bóng gửi", "bubble-out-ink", "bubble-out"], ["chữ nút/màu nhấn", "accent-ink", "accent"], ["chữ phụ/mặt", "muted", "surface"]]) {
      assert.ok(ratio(v[fg], v[bg]) >= 4.5, `${t}: ${name} chỉ ${ratio(v[fg], v[bg]).toFixed(1)}:1 (< 4,5)`);
    }
  }
});
