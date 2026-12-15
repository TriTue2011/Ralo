"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const appSrc = fs.readFileSync(path.join(__dirname, "../static/zalo/app.js"), "utf8");
const blockStart = appSrc.indexOf("// ---- Ghim/bỏ ghim từng mục bảng tin nhóm ----");
const blockEnd = appSrc.indexOf("const PIN_URL_RE", blockStart);
assert.ok(blockStart >= 0 && blockEnd > blockStart, "phải tìm thấy khối chức năng ghim bảng tin trong app.js");
const featureSource = appSrc.slice(blockStart, blockEnd);
const boardStart = appSrc.indexOf("function renderGroupBoardBody(el, row, bd) {");
const boardEnd = appSrc.indexOf("\nfunction infoGroupBoardSubPage(", boardStart);
assert.ok(boardStart >= 0 && boardEnd > boardStart, "phải tìm thấy renderer bảng tin trong renderGroupBoardBody");
const boardSource = appSrc.slice(boardStart, boardEnd);

function boardSection(items, feature) {
  const makeNode = (tag, props, ...children) => ({ tag, props: props || {}, children: children.flat().filter((x) => x != null && x !== false) });
  const out = [];
  const context = {
    bd: { items }, out, h: makeNode, row: group, special: false,
    put: (_el, node) => out.push(node),
    boardItemTopicId: feature.boardItemTopicId, boardItemTitle: feature.boardItemTitle,
    boardItemTypeLabel: feature.boardItemTypeLabel, isBoardItemPinned: feature.isBoardItemPinned,
    toggleBoardPin: feature.toggleBoardPin,
  };
  vm.runInNewContext(`${boardSource}\nrenderGroupBoardBody(null, row, bd);`, context);
  return out[out.length - 1];
}

function findButtons(node) {
  return (node.children || []).flatMap((child) => child && child.tag === "button" ? [child] : (child && child.tag ? findButtons(child) : []));
}
const plain = (value) => JSON.parse(JSON.stringify(value));

function featureHarness() {
  const calls = [];
  const toasts = [];
  const refreshed = [];
  const S = { pinTopics: [], pinBoardVersion: 0, cur: null };
  const context = {
    S,
    svcOn: async (row, action, args) => { calls.push({ row, action, args }); return { ok: true }; },
    toast: (message) => toasts.push(message),
    loadGroupPins: async (row, force) => refreshed.push({ row, force }),
    resetInfoCache: () => { refreshed.push("reset"); },
    syncInfo: () => { refreshed.push("sync"); },
  };
  vm.runInNewContext(`${featureSource}\nglobalThis.__feature = {boardItemTopicId, boardItemTitle, boardItemTypeLabel, isBoardItemPinned, toggleBoardPin, unpinPinBarItem};`, context);
  return { ...context.__feature, S, calls, toasts, refreshed };
}

const group = { id: "g100", type: "group" };
const poll = { boardType: 3, data: { poll_id: "42", question: "Họp mấy giờ?" } };
const note = { boardType: 0, data: { id: "7", title: "Nội quy nhóm" } };

test("1. Nhận dạng ID, tiêu đề, nhãn và trạng thái ghim theo cả ID lẫn loại", () => {
  const h = featureHarness();
  assert.equal(h.boardItemTopicId(poll), "42");
  assert.equal(h.boardItemTopicId(note), "7");
  assert.equal(h.boardItemTitle(poll), "Họp mấy giờ?");
  assert.equal(h.boardItemTitle(note), "Nội quy nhóm");
  assert.equal(h.boardItemTypeLabel(poll), "Bình chọn");
  h.S.pinTopics = [{ id: "42", type: 3 }, { id: "42", type: 2 }];
  assert.equal(h.isBoardItemPinned(poll), true);
  assert.equal(h.isBoardItemPinned({ boardType: 1, data: { id: "42" } }), false);
  assert.equal(h.isBoardItemPinned({ boardType: 3, data: {} }), false);
});

test("2. Renderer vẽ đúng nút và thao tác từng mục gọi đúng action với đúng tham số", async () => {
  const h = featureHarness();
  h.S.pinTopics = [{ id: "42", type: 3 }];
  h.S.pinBoardVersion = 456;
  const section = boardSection([poll, note], h);
  const buttons = findButtons(section);
  assert.deepEqual(buttons.map((b) => b.children.join("")), ["Bỏ ghim", "Ghim"]);
  await buttons[1].props.onclick({ currentTarget: {} });
  await buttons[0].props.onclick({ currentTarget: {} });
  assert.deepEqual(h.calls.map((c) => c.action), ["pin_board_topic", "unpin_board_topic"]);
  assert.equal(h.calls[0].row, group);
  assert.deepEqual(plain(h.calls[0].args), { groupId: "g100", topicId: "7", type: 0 });
  assert.deepEqual(plain(h.calls[1].args), { groupId: "g100", topic: { topicId: "42", topicType: 3 }, boardVersion: 456 });
  assert.deepEqual(h.refreshed, [
    { row: group, force: true }, "reset", "sync",
    { row: group, force: true }, "reset", "sync",
  ]);
});

test("3. Bỏ ghim mục đã ghim gửi dạng dây topicId/topicType và boardVersion", async () => {
  const h = featureHarness();
  h.S.pinTopics = [{ id: "42", type: 3 }];
  h.S.pinBoardVersion = 987;
  assert.equal(await h.toggleBoardPin(group, poll), true);
  assert.equal(h.calls.length, 1);
  assert.equal(h.calls[0].action, "unpin_board_topic");
  assert.deepEqual(plain(h.calls[0].args), {
    groupId: "g100",
    topic: { topicId: "42", topicType: 3 },
    boardVersion: 987,
  });
});

test("4. Thanh ghim bỏ đúng tin nhắn; mục không có ID không gọi action", async () => {
  const h = featureHarness();
  h.S.cur = group;
  h.S.pinBoardVersion = 55;
  assert.equal(await h.unpinPinBarItem({ id: "110", type: 2 }), true);
  assert.equal(h.calls[0].action, "unpin_board_topic");
  assert.deepEqual(plain(h.calls[0].args), {
    groupId: "g100",
    topic: { topicId: "110", topicType: 2 },
    boardVersion: 55,
  });
  assert.deepEqual(h.refreshed, [{ row: group, force: true }, "reset", "sync"]);
  h.calls.length = 0;
  h.refreshed.length = 0;
  assert.equal(await h.toggleBoardPin(group, { boardType: 3, data: {} }), false);
  assert.equal(h.calls.length, 0);
});
