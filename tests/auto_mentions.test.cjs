// autoMentions (app.js): «@Tên» gõ tay khớp ĐÚNG tên thành viên nhóm ⇒ thành thẻ nhắc tên thật (27/11 — điện thoại không báo người được nhắc).
const test = require("node:test"), assert = require("node:assert"), fs = require("fs"), path = require("path");
const src = fs.readFileSync(path.join(__dirname, "..", "static", "zalo", "app.js"), "utf8");
const body = src.slice(src.indexOf("function autoMentions("), src.indexOf("function pickMention("));
const members = [{ id: "1", n: "Lee Dzung" }, { id: "2", n: "Lan" }, { id: "3", n: "Lan Anh" }, { id: "4", n: "Long" }];
const autoMentions = new Function("groupMembers", "displayName", body + "; return autoMentions;")(() => members, (m) => m.n);
const uids = (t, p) => autoMentions(t, p || []).map((x) => x.uid);
test("tên gõ tay khớp thành viên thành thẻ", () => assert.deepStrictEqual(uids("@Lee Dzung subaent nên phải làm"), ["1"]));
test("tên dài khớp trước, theo thứ tự trong tin", () => assert.deepStrictEqual(uids("chào @Lan Anh và @Lan nhé"), ["3", "2"]));
test("thứ tự theo vị trí xuất hiện", () => assert.deepStrictEqual(uids("@Long và @Lee Dzung"), ["4", "1"]));
test("chữ dính liền sau tên không phải thẻ", () => assert.deepStrictEqual(uids("@Longer không phải ai"), []));
test("@ giữa từ (email) không phải thẻ", () => assert.deepStrictEqual(uids("email a@Lan.vn"), []));
test("tên đã chọn từ gợi ý không bị nhân đôi", () => assert.deepStrictEqual(uids("@Lee Dzung hi", [{ uid: "1", name: "Lee Dzung" }]), ["1"]));
