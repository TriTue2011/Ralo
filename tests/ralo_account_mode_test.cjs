"use strict";
const test = require("node:test"), assert = require("node:assert/strict"), fs = require("node:fs"), vm = require("node:vm");
const source = fs.readFileSync(require("node:path").join(__dirname, "../static/zalo/app.js"), "utf8");
function setup(mode, confirm = true) {
  const calls = [], logins = [];
  const ctx = {clientKindLabel:c => ({pc:"PC",web:"Web"}[c] || ""), h:(tag, props, ...children) => ({tag, ...props, children}), encodeURIComponent,
    api:async (...args) => {calls.push(args); return {ok:true};}, reloadApp:() => {}, uiConfirm:async () => confirm};
  vm.createContext(ctx);
  vm.runInContext(source.slice(source.indexOf("function accountModeControls("), source.indexOf("async function setAccounts()")), ctx);
  const form = ctx.accountModeControls({uid:"one", mode, mobile:{logged_in:true}}, () => {}, a => logins.push(a.uid));
  return {calls, logins, form, text:JSON.stringify(form)};
}
test("đường đăng nhập là nhãn; không thể đổi bằng cách gán chế độ", () => {
  for (const mode of ["pc", "web", "mobile"]) {
    const t = setup(mode);
    assert.ok(!t.text.includes('"tag":"select"'));
    assert.match(t.text, /Đường đăng nhập/);
    assert.ok(!t.text.includes("Cả hai"));
  }
});
test("đăng nhập lại và đăng xuất điện thoại ghim UID; huỷ không gọi API", async () => {
  const t = setup("mobile");
  await t.form.children[0].onclick(); assert.deepEqual(t.logins, ["one"]);
  const logout = t.form.children.find(c => c && c.children && c.children[0] === "Đăng xuất riêng điện thoại");
  await logout.onclick(); assert.equal(t.calls[0][0], "/api/mobile/logout?account=one");
  assert.equal(t.calls[0][2].account, "one");
  const cancel = setup("mobile", false);
  await cancel.form.children.find(c => c && c.children && c.children[0] === "Đăng xuất riêng điện thoại").onclick();
  assert.equal(cancel.calls.length, 0);
});
test("login_id tách khỏi tài khoản đang dùng", () => {
  const line = source.split("\n").find(l => l.startsWith("const withAcct ="));
  const ctx = {S:{uid:"old"}, encodeURIComponent}; vm.createContext(ctx);
  vm.runInContext(line + ';globalThis.route = withAcct;', ctx);
  assert.equal(ctx.route("/api/mobile/otp/verify?login_id=pending"), "/api/mobile/otp/verify?login_id=pending");
  assert.equal(ctx.route("/api/mobile/status"), "/api/mobile/status?account=old");
});

test("chuyển PC sang Điện thoại gọi mode API sau xác nhận rủi ro", async () => {
  const t = setup("pc");
  await t.form.children.find(c => c && c.children && c.children[0] === "Chuyển sang Điện thoại").onclick();
  assert.equal(t.calls[0][0], "/api/account/one/mode");
  assert.equal(t.calls[0][2].mode, "mobile");
  assert.equal(t.calls[0][2].risk_ack, true);
  assert.deepEqual(t.logins, ["one"]);
  const cancel = setup("pc", false);
  await cancel.form.children.find(c => c && c.children && c.children[0] === "Chuyển sang Điện thoại").onclick();
  assert.equal(cancel.calls.length, 0);
});

test("mỗi chế độ có đúng hai đích còn lại; PC và Web đổi riêng", async () => {
  const labels = {pc:"PC",web:"Web",mobile:"Điện thoại"};
  for (const mode of Object.keys(labels)) {
    const t = setup(mode);
    for (const target of Object.keys(labels)) {
      const button = t.form.children.find(c => c && c.children && c.children[0] === "Chuyển sang " + labels[target]);
      assert.equal(!!button, target !== mode);
      if (button) {
        await button.onclick();
        assert.equal(t.calls.at(-1)[2].mode,target);
      }
    }
  }
});
