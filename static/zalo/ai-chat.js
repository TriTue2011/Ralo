/* Ralo — Trợ lý AI trong khung chat (P1: chỉ điền vào ô nháp, không bao giờ tự gửi).
   Tương thích Safari 15 (macOS): chỉ dùng cú pháp và API chuẩn ES2020. */
(function (global) {
  "use strict";

  let _reqSeq = 0;
  let _popEl = null;
  let _anchorEl = null;
  let _docClick = null;
  let _docKey = null;

  function elById(id) {
    return typeof document !== "undefined" ? document.getElementById(id) : null;
  }

  function removeNode(node) {
    if (!node) return;
    if (typeof node.remove === "function") node.remove();
    else if (node.parentNode && typeof node.parentNode.removeChild === "function") {
      node.parentNode.removeChild(node);
    }
  }

  function findLastTextMessage(S) {
    const msgs = S && Array.isArray(S.msgs) ? S.msgs : [];
    for (let i = msgs.length - 1; i >= 0; i--) {
      const m = msgs[i];
      if (m && (m.kind || "text") === "text" && typeof m.text === "string" && m.text.trim()) {
        return m.text;
      }
    }
    return "";
  }

  function mapAiError(r) {
    const code = r && r.error ? String(r.error) : "";
    if (code === "chua_cau_hinh_ai") {
      return "Chưa cấu hình nguồn AI — mở Cài đặt → AI & API Keys";
    }
    if (code === "nguon_ai_loi") {
      const step = r && r.step ? " (" + String(r.step) + ")" : "";
      const detail = r && r.detail ? ": " + String(r.detail) : " — kiểm tra cấu hình hoặc kết nối nguồn AI.";
      return "Nguồn AI trả lỗi" + step + detail;
    }
    if (code === "qua_gioi_han") {
      return "Thao tác quá nhanh, thử lại sau ít phút";
    }
    if (code === "chua_dang_nhap") {
      return "Phiên PC/Web chưa đăng nhập.";
    }
    if (code === "khong_co_tin_nhan") {
      return "Chưa có tin nhắn để tạo gợi ý.";
    }
    return code || "Không thể tạo gợi ý AI.";
  }

  function setBusyUi(ctx, active, label, onCancel) {
    const btn = elById("btn-ai-assist");
    if (btn) {
      if (active) btn.setAttribute("aria-busy", "true");
      else btn.removeAttribute("aria-busy");
    }
    const existing = elById("ai-assist-bar");
    if (existing) removeNode(existing);
    if (!active || !ctx || typeof ctx.h !== "function") return;

    const bar = ctx.h(
      "div",
      {
        id: "ai-assist-bar",
        class: "ai-assist-bar",
        role: "status",
        "aria-live": "polite",
        style: "display:flex;align-items:center;justify-content:space-between;gap:8px;padding:6px 12px;font-size:13px;border-bottom:1px solid var(--line,#e2e8f0)"
      },
      ctx.h("span", { class: "ai-assist-status" }, label || "✦ Đang tạo gợi ý AI…"),
      ctx.h(
        "button",
        {
          type: "button",
          class: "btn sm ai-assist-cancel",
          onclick: onCancel
        },
        "Huỷ"
      )
    );
    const comp = elById("composer");
    if (comp && typeof comp.insertBefore === "function") {
      comp.insertBefore(bar, comp.firstChild || null);
    } else if (typeof document !== "undefined" && document.body && typeof document.body.append === "function") {
      document.body.append(bar);
    }
  }

  function closeComposerMenu() {
    if (_docClick && typeof document !== "undefined" && typeof document.removeEventListener === "function") {
      document.removeEventListener("click", _docClick);
      _docClick = null;
    }
    if (_docKey && typeof document !== "undefined" && typeof document.removeEventListener === "function") {
      document.removeEventListener("keydown", _docKey);
      _docKey = null;
    }
    if (_popEl) {
      removeNode(_popEl);
      _popEl = null;
    }
    const existing = elById("ai-assist-pop");
    if (existing) removeNode(existing);
    _anchorEl = null;
  }

  function openComposerMenu(ctx, anchorEl) {
    if (_popEl || elById("ai-assist-pop")) {
      closeComposerMenu();
      return;
    }
    if (ctx && typeof ctx.closePop === "function") ctx.closePop();
    const h = ctx && ctx.h;
    if (typeof h !== "function") return;

    const lastText = findLastTextMessage(ctx.S);
    const titleEl = h(
      "div",
      {
        class: "ai-assist-title",
        style: "padding:6px 14px 4px;font-size:12px;font-weight:600;color:var(--muted,#64748b)"
      },
      "Trợ lý AI (chỉ điền nháp)"
    );
    const btnReply = h(
      "button",
      {
        type: "button",
        role: "menuitem",
        onclick: function () {
          closeComposerMenu();
          runSuggest(ctx, { action: "reply" });
        }
      },
      "✦ Gợi ý trả lời"
    );
    const btnSummarize = h(
      "button",
      {
        type: "button",
        role: "menuitem",
        onclick: function () {
          closeComposerMenu();
          runSuggest(ctx, { action: "summarize", count: 15 });
        }
      },
      "✦ Tóm tắt 15 tin gần đây"
    );
    const btnTranslate = h(
      "button",
      {
        type: "button",
        role: "menuitem",
        disabled: !lastText,
        onclick: function () {
          if (!lastText) {
            if (typeof ctx.toast === "function") ctx.toast("Không có tin nhắn văn bản nào để dịch.");
            return;
          }
          closeComposerMenu();
          runSuggest(ctx, { action: "translate", target_text: lastText });
        }
      },
      "✦ Dịch tin gần nhất"
    );
    const btnSettings = h(
      "button",
      {
        type: "button",
        role: "menuitem",
        onclick: function () {
          closeComposerMenu();
          if (typeof ctx.openSettings === "function") ctx.openSettings("ai");
        }
      },
      typeof ctx.svg === "function" ? ctx.svg("cog") : null,
      "Cài đặt AI & API Keys…"
    );

    const pop = h(
      "div",
      {
        id: "ai-assist-pop",
        class: "pop ai-assist-pop",
        role: "menu",
        "aria-label": "Trợ lý AI"
      },
      titleEl,
      btnReply,
      btnSummarize,
      btnTranslate,
      h("hr"),
      btnSettings
    );

    if (typeof document !== "undefined" && document.body && typeof document.body.append === "function") {
      document.body.append(pop);
    }
    _popEl = pop;
    _anchorEl = anchorEl || null;

    if (anchorEl && typeof anchorEl.getBoundingClientRect === "function") {
      const r = anchorEl.getBoundingClientRect();
      const w = pop.offsetWidth || 240;
      const hgt = pop.offsetHeight || 190;
      const vw = (typeof window !== "undefined" && window.innerWidth) || 1024;
      const vh = (typeof window !== "undefined" && window.innerHeight) || 768;
      let left = r.left || 0;
      let top = (r.top || 0) - hgt - 6;
      if (top < 8) top = (r.bottom || 0) + 6;
      left = Math.max(8, Math.min(left, vw - w - 8));
      top = Math.max(8, Math.min(top, vh - hgt - 8));
      pop.style.left = left + "px";
      pop.style.top = top + "px";
    }

    _docClick = function (e) {
      const t = e && e.target;
      if (!t) {
        closeComposerMenu();
        return;
      }
      if (_popEl && (t === _popEl || (typeof _popEl.contains === "function" && _popEl.contains(t)))) return;
      if (_anchorEl && (t === _anchorEl || (typeof _anchorEl.contains === "function" && _anchorEl.contains(t)))) return;
      closeComposerMenu();
    };
    _docKey = function (e) {
      if (e && e.key === "Escape") {
        if (typeof e.preventDefault === "function") e.preventDefault();
        closeComposerMenu();
      }
    };
    if (typeof document !== "undefined" && typeof document.addEventListener === "function") {
      document.addEventListener("click", _docClick);
      document.addEventListener("keydown", _docKey);
    }
  }

  function msgMenuItems(ctx, m) {
    if (!ctx || !ctx.S || !ctx.S.cur) return [];
    const items = [
      {
        label: "Gợi ý trả lời (AI)",
        icon: "sparkles",
        run: function () {
          return runSuggest(ctx, { action: "reply" });
        }
      }
    ];
    if (m && (m.kind || "text") === "text" && m.text) {
      items.push({
        label: "Dịch tin này (AI)",
        icon: "sparkles",
        run: function () {
          return runSuggest(ctx, { action: "translate", target_text: m.text });
        }
      });
    }
    return items;
  }

  async function runSuggest(ctx, opts) {
    const o = opts || {};
    if (!ctx || !ctx.S || !ctx.S.cur) {
      if (ctx && typeof ctx.toast === "function") ctx.toast("Chọn một hội thoại trước.");
      return null;
    }

    const mySeq = ++_reqSeq;
    const targetCur = ctx.S.cur;
    const action = o.action || "reply";
    const statusLabel = action === "summarize"
      ? "✦ Đang tóm tắt hội thoại…"
      : (action === "translate" ? "✦ Đang dịch tin nhắn…" : "✦ Đang tạo gợi ý trả lời…");

    const clearIfCurrent = function () {
      if (_reqSeq === mySeq) setBusyUi(ctx, false);
    };

    setBusyUi(ctx, true, statusLabel, function () {
      if (_reqSeq === mySeq) {
        _reqSeq++;
        setBusyUi(ctx, false);
      }
    });

    const payload = {
      thread_id: String(targetCur.id),
      thread_type: targetCur.type === "group" ? "group" : "user",
      action: action,
      count: o.count || 15,
      target_text: o.target_text || undefined,
      target_lang: o.target_lang || "vi",
      instruction: o.instruction || ""
    };

    let r = null;
    try {
      r = await ctx.api("/api/ai/suggest", "POST", payload);
    } catch (err) {
      if (_reqSeq !== mySeq || !ctx.S || ctx.S.cur !== targetCur) {
        clearIfCurrent();
        return null;
      }
      clearIfCurrent();
      const catchMsg = mapAiError({ error: err && err.message ? err.message : "Không thể kết nối máy chủ." });
      if (typeof ctx.toast === "function") ctx.toast(catchMsg, 4500);
      return { error: catchMsg };
    }

    if (_reqSeq !== mySeq || !ctx.S || ctx.S.cur !== targetCur) {
      clearIfCurrent();
      return null;
    }
    clearIfCurrent();

    if (r && r.text) {
      if (typeof ctx.fillDraft === "function") ctx.fillDraft(String(r.text));
      if (typeof ctx.toast === "function") ctx.toast("Đã điền gợi ý AI vào ô nháp — kiểm tra lại trước khi gửi.");
      return r;
    }

    const errMsg = mapAiError(r);
    if (typeof ctx.toast === "function") ctx.toast(errMsg, 4500);
    return r || { error: errMsg };
  }

  global.RaloAiChat = {
    openComposerMenu: openComposerMenu,
    closeComposerMenu: closeComposerMenu,
    msgMenuItems: msgMenuItems,
    runSuggest: runSuggest
  };
})(typeof window !== "undefined" ? window : globalThis);
