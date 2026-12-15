// Hồi quy phiếu RALO-TRIEN-KHAI-1-10: UI báo cáo vi phạm (P1-4) dùng send_report có sẵn.
// 3 bước: chọn lý do -> xem lại -> xác nhận; mock mặc định BẬT, không gửi thật.
"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), "utf8");

const appSrc = read("static/zalo/app.js");
const classicSrc = read("static/app.js");
const indexHtml = read("static/zalo/index.html");
const appCss = read("static/zalo/app.css");

// Chỉ lấy các hàm thuần (không chạm DOM) ra khỏi khối báo cáo để chạy thật trong vm.
const blockMatch = appSrc.match(/\/\/ ---- bao-cao-vi-pham \(P1-4\) BEGIN ----([\s\S]*?)\/\/ ---- bao-cao-vi-pham \(P1-4\) END ----/);
assert.ok(blockMatch, "Tìm thấy khối báo cáo vi phạm trong static/zalo/app.js");
const block = blockMatch[1];
// Chay khoi trich trong CUNG realm voi test: vm.runInNewContext tao realm moi,
// object tao trong do co prototype khac realm chinh nen assert.deepStrictEqual
// luon hong du gia tri dung (M1, REVIEW FAIL). Boc khoi trong mot ham roi chay
// bang vm.runInThisContext de moi gia tri mang prototype cua realm chinh.
// Dung noi chuoi (khong dung template literal) de noi dung khoi khong bi noi suy.
const factory = vm.runInThisContext(
  "(function (module) {\n" + block + "\nmodule.exports = { REPORT_REASONS, reportReasonLabel, reportValidate, reportPayload };\n})",
  { filename: "bao-cao-vi-pham-block.cjs" }
);
const mod = { exports: {} };
factory(mod);
const { REPORT_REASONS, reportReasonLabel, reportValidate, reportPayload } = mod.exports;

test("nút Báo cáo ở header khung chat, icon cờ đã đăng ký", () => {
  assert.match(indexHtml, /id="btn-report"[^>]*aria-label="Báo cáo vi phạm"/);
  assert.match(indexHtml, /id="btn-report"[^>]*>[\s\S]{0,80}data-i="flag"/);
  assert.match(appSrc, /flag: '<path d="M4 15s1-1 4-1 5 2 8 2 4-1 4-1V3/);
  assert.match(appSrc, /\$\("btn-report"\)\.addEventListener\("click", \(\) => openReportDialog\(\)\)/);
});

test("bảng lý do đủ 11 mã 0..=10, mã 0 bắt buộc ghi nội dung", () => {
  assert.equal(REPORT_REASONS.length, 11);
  assert.deepEqual(REPORT_REASONS.map((r) => r.code), [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
  assert.match(REPORT_REASONS[0].label, /cần ghi rõ nội dung/);
  assert.equal(reportReasonLabel(0), REPORT_REASONS[0].label);
  assert.equal(reportReasonLabel(3), "Lý do 3");
  assert.equal(reportReasonLabel(99), "Lý do 99");
});

test("reportValidate: chặn sớm đúng luật server (svc_native.rs send_report)", () => {
  assert.equal(reportValidate(3, ""), "");
  assert.equal(reportValidate(0, "nội dung khác"), "");
  assert.match(reportValidate(0, ""), /cần ghi rõ nội dung/);
  assert.match(reportValidate(0, "   "), /cần ghi rõ nội dung/);
  assert.match(reportValidate(99, ""), /0–10/);
  assert.match(reportValidate(-1, ""), /0–10/);
  assert.match(reportValidate("3", ""), /0–10/);
  assert.match(reportValidate(3.5, ""), /0–10/);
});

test("reportPayload: đúng body POST /api/svc/send_report, content chỉ gửi khi có chữ", () => {
  assert.deepEqual(reportPayload("u1", "user", 3, "spam"), { thread_id: "u1", type: "user", reason: 3, content: "spam" });
  assert.deepEqual(reportPayload("g1", "group", 1, ""), { thread_id: "g1", type: "group", reason: 1 });
  assert.deepEqual(reportPayload("g1", "group", 0, "  khác  "), { thread_id: "g1", type: "group", reason: 0, content: "  khác  " });
  assert.deepEqual(reportPayload(123, "user", 10, ""), { thread_id: "123", type: "user", reason: 10 });
});

test("webui chỉ gọi send_report có sẵn, không gọi thẳng /api/report/abuse-v2", () => {
  assert.equal(appSrc.split('api("/api/svc/send_report"').length - 1, 1, "chỉ 1 chỗ gọi send_report (comment/nhãn xem lại không tính)");
  assert.match(block, /api\("\/api\/svc\/send_report", "POST", payload\(\)\)/);
  assert.doesNotMatch(appSrc, /\/api\/report\/abuse-v2/, "webui chính không gọi thẳng abuse-v2");
  assert.doesNotMatch(classicSrc, /\/api\/report\/abuse-v2/, "webui cổ điển không gọi thẳng abuse-v2");
});

test("mock mặc định BẬT: nhánh mock trả về trước khi gọi mạng", () => {
  assert.match(block, /mock: true/);
  assert.match(block, /Chế độ thử \(mock\) — chỉ xem trước, không gửi thật/);
  const mockPos = block.indexOf("if (st.mock) {");
  const apiPos = block.indexOf('api("/api/svc/send_report"');
  assert.ok(mockPos > 0 && apiPos > mockPos, "nhánh mock đứng trước lệnh gọi mạng");
  assert.match(block, /Chạy thử xong \(mock\): đã xem trước đầy đủ, chưa gửi gì lên máy chủ/);
});

test("lỗi gửi được hiện đúng thông báo server, không nuốt lỗi", () => {
  assert.equal(block.split("Gửi báo cáo lỗi: ").length - 1, 2, "cả lỗi mạng (catch) và lỗi server (r.error) đều hiện");
  assert.match(block, /goBtn\.disabled = true/);
});

test("dialog không dùng innerHTML với dữ liệu người dùng", () => {
  assert.doesNotMatch(block, /innerHTML/);
  assert.match(block, /h\("pre", \{ class: "report-payload mono" \}, JSON\.stringify\(p, null, 2\)\)/);
});

test("CSS cho dialog báo cáo có đủ", () => {
  for (const cls of [".report-dlg select", ".report-dlg textarea", ".report-err", ".report-warn", ".report-note", ".report-payload"]) {
    assert.ok(appCss.includes(cls), "thiếu " + cls + " trong static/zalo/app.css");
  }
});
