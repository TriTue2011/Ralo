// Kiểm thử tìm lịch sử local (B7, tách P2-7):
// 1. historySearchScopeNote: dòng ghi chú phạm vi luôn nói rõ chỉ tìm trong dữ
//    liệu đã lưu trên máy này, không phải toàn bộ lịch sử trên server.
// 2. historySearchRowText: một dòng kết quả (giờ · người gửi: nội dung), dùng
//    file_name khi không có text, "[Tin không có chữ]" khi không có gì.
// 3. Tĩnh: app.js gọi /api/history/search, khối tìm không dùng innerHTML (dữ
//    liệu người dùng chỉ qua textContent), draw() bỏ qua lượt làm mới khi đang
//    gõ trong ô tìm, bấm kết quả mở đúng hội thoại bằng openThread.
// Chạy các hàm trích từ app.js trong CÙNG realm (vm.runInThisContext) để
// assert so sánh chuỗi không lệch prototype — bài học từ phiếu -10 (M1).
"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const appJs = fs.readFileSync(path.join(ROOT, "static/zalo/app.js"), "utf8");

// Trích một hàm function ...(...) { ... } khỏi app.js bằng đếm dấu ngoặc.
function extractFunction(src, name) {
  const start = src.indexOf("function " + name + "(");
  assert.notEqual(start, -1, "không tìm thấy " + name + " trong app.js");
  const brace = src.indexOf("{", start);
  let depth = 0;
  for (let i = brace; i < src.length; i += 1) {
    if (src[i] === "{") depth += 1;
    if (src[i] === "}") {
      depth -= 1;
      if (depth === 0) return src.slice(start, i + 1);
    }
  }
  throw new Error("không đóng ngoặc được " + name);
}

const fmtTimeSrc = extractFunction(appJs, "fmtTime");
const scopeNoteSrc = extractFunction(appJs, "historySearchScopeNote");
const rowTextSrc = extractFunction(appJs, "historySearchRowText");
// pad() là helper fmtTime dùng tới (app.js: const pad = (n) => ...).
vm.runInThisContext("const pad = (n) => String(n).padStart(2, \"0\");\n" + fmtTimeSrc + "\n" + scopeNoteSrc + "\n" + rowTextSrc + "\n");

test("historySearchScopeNote luôn ghi rõ phạm vi local", () => {
  assert.equal(
    historySearchScopeNote({ total: 3, scanned: 5 }),
    "Tìm thấy 3 kết quả trong 5 tin đã quét trên máy này — không phải toàn bộ lịch sử trên server/điện thoại; tin chưa đồng bộ sẽ không xuất hiện."
  );
  assert.equal(
    historySearchScopeNote({ total: 0, scanned: 5 }),
    "Tìm thấy 0 kết quả trong 5 tin đã quét trên máy này — không phải toàn bộ lịch sử trên server/điện thoại; tin chưa đồng bộ sẽ không xuất hiện."
  );
  assert.equal(historySearchScopeNote({}), "Tìm thấy 0 kết quả trong 0 tin đã quét trên máy này — không phải toàn bộ lịch sử trên server/điện thoại; tin chưa đồng bộ sẽ không xuất hiện.");
  assert.equal(historySearchScopeNote({ error: "q_khong_duoc_trong" }), "Không tìm được: q_khong_duoc_trong");
  assert.equal(historySearchScopeNote(null), "Không tìm được: lỗi kết nối");
});

test("historySearchRowText: giờ, người gửi, nội dung và các trường hợp thiếu", () => {
  const row = historySearchRowText({ time: 1700000000, sender_name: "Bạn A", text: "Hà Nội họp lúc 9h" });
  assert.match(row, /^\d{2}:\d{2} · Bạn A: Hà Nội họp lúc 9h$/);
  assert.equal(historySearchRowText({ text: "chỉ có chữ" }), "chỉ có chữ");
  assert.equal(historySearchRowText({ file_name: "bao-cao.pdf" }), "bao-cao.pdf");
  assert.equal(historySearchRowText({}), "[Tin không có chữ]");
  assert.equal(historySearchRowText(null), "[Tin không có chữ]");
});

test("app.js: gọi endpoint tìm kiếm, không innerHTML, giữ con trỏ khi gõ, mở đúng hội thoại", () => {
  assert.ok(appJs.includes("/api/history/search?"), "thiếu lời gọi /api/history/search");
  assert.ok(appJs.includes('id: "hs-search-q"'), "thiếu ô tìm hs-search-q");
  assert.ok(appJs.includes('id: "set-history-search"'), "thiếu panel tìm lịch sử");
  const searchBlockStart = appJs.indexOf('id: "set-history-search"');
  const searchBlockEnd = appJs.indexOf("function renderHistorySearch", searchBlockStart);
  const searchBlock = appJs.slice(searchBlockStart, searchBlockEnd);
  assert.ok(!searchBlock.includes("innerHTML"), "khối tìm không được dùng innerHTML (dữ liệu người dùng phải qua textContent)");
  assert.ok(appJs.includes("hsSearchPanel.contains(active)"), "thiếu chặn làm mới khi đang gõ trong ô tìm");
  assert.ok(appJs.includes("openThread({ type: m.thread_type"), "bấm kết quả phải mở hội thoại bằng openThread");
  assert.ok(appJs.includes("historySearchScopeNote(d)"), "ghi chú phạm vi phải vẽ từ historySearchScopeNote");
});

test("Rust: endpoint đăng ký + trả scope local", () => {
  const restRs = fs.readFileSync(path.join(ROOT, "src/rest.rs"), "utf8");
  const receiveRs = fs.readFileSync(path.join(ROOT, "src/rest/receive.rs"), "utf8");
  assert.ok(restRs.includes('"/api/history/search"'), "thiếu route /api/history/search trong rest.rs");
  assert.ok(receiveRs.includes('"scope": "local"'), "response tìm kiếm phải ghi scope local");
  assert.ok(receiveRs.includes("KHÔNG phải toàn bộ"), "notice phải nói rõ không phải toàn bộ lịch sử server");
  const contract = fs.readFileSync(path.join(ROOT, "tests/contract/kiem_hop_dong.py"), "utf8");
  assert.ok(contract.includes("/api/history/search?q=test"), "thiếu route trong hợp đồng kiem_hop_dong.py");
});
