/* Ralo — Giao diện cài đặt AI & API Keys và Menu Chức năng.
   Thuần JS ES2020 (tương thích Safari 15 macOS), chỉ dựng DOM qua h()/textContent, không script inline. */
(() => {
  "use strict";

  const NS = "http://www.w3.org/2000/svg";
  const hasOwn = (obj, k) => Boolean(obj && Object.prototype.hasOwnProperty.call(obj, k));

  const FALLBACK_ICONS = {
    sparkles: [
      ["path", { d: "M12 3l1.7 4.8L18.5 9.5l-4.8 1.7L12 16l-1.7-4.8L5.5 9.5l4.8-1.7z" }],
      ["path", { d: "M19 3v3M17.5 4.5h3M5 17v3M3.5 18.5h3" }],
    ],
    workflow: [
      ["rect", { x: "3", y: "4", width: "6", height: "6", rx: "1.5" }],
      ["rect", { x: "15", y: "14", width: "6", height: "6", rx: "1.5" }],
      ["path", { d: "M9 7h4a2 2 0 0 1 2 2v5" }],
    ],
    palette: [
      ["path", { d: "M12 3a9 9 0 1 0 0 18 2 2 0 0 0 2-2 1.8 1.8 0 0 1 1.8-1.8H18a3 3 0 0 0 3-3A9 9 0 0 0 12 3z" }],
      ["circle", { cx: "7.5", cy: "10.5", r: "1" }],
      ["circle", { cx: "10.5", cy: "7.5", r: "1" }],
      ["circle", { cx: "14.5", cy: "7.5", r: "1" }],
    ],
    shield: [
      ["path", { d: "M12 3l7 3v5c0 4.5-3 8.4-7 10-4-1.6-7-5.5-7-10V6l7-3z" }],
    ],
    info: [
      ["circle", { cx: "12", cy: "12", r: "9" }],
      ["path", { d: "M12 16v-4M12 8h.01" }],
    ],
    eye_off: [
      ["path", { d: "M3 3l18 18" }],
      ["path", { d: "M10.6 10.6a2 2 0 0 0 2.8 2.8" }],
      ["path", { d: "M9.9 5.1A9.8 9.8 0 0 1 12 5c6.4 0 10 7 10 7a16.7 16.7 0 0 1-3.3 4.3" }],
      ["path", { d: "M6.6 6.6C4.2 8.2 2 12 2 12s3.6 7 10 7c1.6 0 3-.4 4.3-1" }],
    ],
    home: [
      ["path", { d: "M3 10.5L12 3l9 7.5V20a1 1 0 0 1-1 1h-5v-6H9v6H4a1 1 0 0 1-1-1z" }],
    ],
  };

  const PLATFORM_DEFS = [
    {
      id: "gemini",
      type: "openai_compat",
      name: "Google Gemini",
      cardTitle: "Google Gemini API Key",
      shortDesc: "Nhanh & Miễn phí",
      defaultScope: "Ngoài Internet",
      defaultIsLan: false,
      defaultBaseUrl: "https://generativelanguage.googleapis.com/v1beta/openai",
      keyPlaceholder: "AIza...",
      modelPlaceholder: "gemini-2.5-flash",
      linkUrl: "https://aistudio.google.com/apikey",
      linkLabel: "Lấy key Gemini tại Google AI Studio",
      icon: "sparkles",
    },
    {
      id: "openai",
      type: "openai_compat",
      name: "OpenAI GPT",
      cardTitle: "OpenAI API Key",
      shortDesc: "GPT-4o / Mini",
      defaultScope: "Ngoài Internet",
      defaultIsLan: false,
      defaultBaseUrl: "https://api.openai.com/v1",
      keyPlaceholder: "sk-...",
      modelPlaceholder: "gpt-4o-mini",
      linkUrl: "https://platform.openai.com/api-keys",
      linkLabel: "Lấy key tại OpenAI Platform",
      icon: "bot",
    },
    {
      id: "custom",
      type: "openai_compat",
      name: "Máy chủ riêng / Proxy",
      cardTitle: "OpenAI tương thích / Máy chủ riêng",
      shortDesc: "OpenAI tương thích: c2a, Claude proxy, glm-5.3…",
      defaultScope: "Tuỳ URL",
      defaultIsLan: false,
      defaultBaseUrl: "",
      urlPlaceholder: "http://c2a:8080/v1",
      keyPlaceholder: "Khoá API (nếu máy chủ yêu cầu)",
      modelPlaceholder: "glm-5.3",
      note: "Hỗ trợ Claude qua máy chủ trung gian, OpenRouter, c2a, w2a.",
      icon: "globe",
    },
    {
      id: "ollama",
      type: "openai_compat",
      name: "Ollama Local",
      cardTitle: "Ollama Local Endpoint",
      shortDesc: "Chạy cục bộ / LAN",
      defaultScope: "Trong LAN",
      defaultIsLan: true,
      defaultBaseUrl: "http://127.0.0.1:11434/v1",
      urlPlaceholder: "http://127.0.0.1:11434/v1",
      keyPlaceholder: "Tuỳ chọn (để trống nếu Ollama không đặt khoá)",
      modelPlaceholder: "qwen2.5:7b",
      icon: "db",
    },
    {
      id: "home_assistant",
      type: "home_assistant",
      name: "Home Assistant AI",
      cardTitle: "Home Assistant AI (Conversation Agent)",
      shortDesc: "Conversation Agent",
      defaultScope: "Trong LAN",
      defaultIsLan: true,
      defaultBaseUrl: "",
      urlPlaceholder: "http://homeassistant.local:8123",
      keyPlaceholder: "Long-Lived Access Token",
      agentPlaceholder: "vd: conversation.openai_conversation",
      note: "Mặc định chỉ dùng cho gợi ý thủ công (P1).",
      icon: "home",
    },
  ];

  const CONFIRM_ERROR_CODES = {
    can_xac_nhan_lai: true,
    can_dat_pin: true,
    need_ai_pin: true,
    sai_mat_khau: true,
    sai_pin: true,
  };

  function putNodes(ctx, el, ...kids) {
    if (!el) return;
    if (ctx && typeof ctx.put === "function") {
      ctx.put(el, ...kids);
      return;
    }
    const flat = [];
    for (let i = 0; i < kids.length; i++) {
      const item = kids[i];
      if (Array.isArray(item)) {
        for (let j = 0; j < item.length; j++) {
          if (item[j] != null && item[j] !== false) flat.push(item[j]);
        }
      } else if (item != null && item !== false) {
        flat.push(item);
      }
    }
    if (typeof el.replaceChildren === "function") {
      el.replaceChildren.apply(el, flat);
    } else {
      while (el.firstChild) el.removeChild(el.firstChild);
      for (let i = 0; i < flat.length; i++) el.appendChild(flat[i]);
    }
  }

  function makeIcon(ctx, name) {
    if (!ctx || typeof ctx.svg !== "function") return null;
    const el = ctx.svg(name);
    if (!el) return null;
    const hasKids = Boolean((el.childNodes && el.childNodes.length) || (el.children && el.children.length));
    if (!hasKids && hasOwn(FALLBACK_ICONS, name) && typeof document !== "undefined" && typeof document.createElementNS === "function") {
      const specs = FALLBACK_ICONS[name];
      for (let i = 0; i < specs.length; i++) {
        const tag = specs[i][0];
        const attrs = specs[i][1];
        const node = document.createElementNS(NS, tag);
        const keys = Object.keys(attrs);
        for (let j = 0; j < keys.length; j++) {
          node.setAttribute(keys[j], attrs[keys[j]]);
        }
        el.appendChild(node);
      }
    }
    return el;
  }

  function makeSection(ctx, id, title, ...kids) {
    if (ctx && typeof ctx.section === "function") {
      return ctx.section.apply(null, [id, title].concat(kids));
    }
    return ctx.h("div", { class: "card", id: id }, ctx.h("h3", {}, title), kids);
  }

  function isLocalOrLanUrl(url) {
    const s = String(url || "").trim();
    if (!s) return false;
    const m = /^https?:\/\/(\[[^\]]+\]|[^/:?#]+)/i.exec(s);
    if (!m) return false;
    const host = m[1].toLowerCase().replace(/^\[|\]$/g, "");
    if (host === "localhost" || host === "127.0.0.1" || host === "::1" || host === "supervisor") return true;
    if (host.endsWith(".local") || host.endsWith(".lan") || host.indexOf(".") === -1) return true;
    if (/^10\./.test(host) || /^192\.168\./.test(host) || /^127\./.test(host)) return true;
    const m172 = /^172\.(\d+)\./.exec(host);
    if (m172) {
      const oct = Number(m172[1]);
      if (oct >= 16 && oct <= 31) return true;
    }
    return false;
  }

  function normalizeSourceType(rawType, fallbackType) {
    const t = String(rawType || "").trim().toLowerCase();
    if (t === "ha" || t === "home_assistant") return "home_assistant";
    if (t === "openai" || t === "openai_compat") return "openai_compat";
    return fallbackType || t;
  }

  function isHaSource(srcOrDef) {
    if (!srcOrDef) return false;
    return normalizeSourceType(srcOrDef.type, "") === "home_assistant" || srcOrDef.id === "home_assistant";
  }

  function normalizeSourcesResponse(data) {
    const rawList = Array.isArray(data)
      ? data
      : (data && Array.isArray(data.sources) ? data.sources : (data && Array.isArray(data.items) ? data.items : []));
    const byId = Object.create(null);
    for (let i = 0; i < rawList.length; i++) {
      const item = rawList[i];
      if (item && item.id) byId[item.id] = item;
    }
    const addonSupervisor = Boolean(data && !Array.isArray(data) && data.addon_supervisor === true);
    let defaultId = "";
    if (data && !Array.isArray(data)) {
      defaultId = String(data.default_source_id || data.default_id || data.default_source || "");
    }
    const merged = [];
    for (let i = 0; i < PLATFORM_DEFS.length; i++) {
      const def = PLATFORM_DEFS[i];
      const srv = byId[def.id] || null;
      const baseUrl = srv && typeof srv.base_url === "string" ? srv.base_url : def.defaultBaseUrl;
      const isLan = srv && typeof srv.is_lan === "boolean"
        ? srv.is_lan
        : (def.id === "custom" ? (baseUrl ? isLocalOrLanUrl(baseUrl) : def.defaultIsLan) : def.defaultIsLan);
      const src = Object.assign({}, srv || {}, {
        id: def.id,
        type: normalizeSourceType(srv && srv.type, def.type),
        name: (srv && srv.name) || def.name,
        base_url: baseUrl,
        model: (srv && typeof srv.model === "string") ? srv.model : "",
        agent_id: (srv && typeof srv.agent_id === "string") ? srv.agent_id : "",
        has_key: Boolean(srv && srv.has_key),
        key_hint: (srv && srv.key_hint) ? String(srv.key_hint) : "",
        state: (srv && srv.state) ? String(srv.state) : "",
        is_lan: isLan,
        _fromServer: Boolean(srv),
      });
      if (!defaultId && srv && (srv.is_default || srv.default)) defaultId = def.id;
      merged.push(src);
    }
    const confirmMode = (data && !Array.isArray(data))
      ? (data.need_ai_pin || data.needs_ai_pin ? "need_ai_pin" : String(data.confirm_mode || ""))
      : "";
    return { sources: merged, addonSupervisor, defaultId, confirmMode };
  }

  function isSourceConfigured(src, addonSupervisor) {
    if (!src) return false;
    if (src.configured === true || src.state === "ok" || src.state === "active" || src.state === "ready") return true;
    if (isHaSource(src)) {
      const hasAgent = Boolean((src.agent_id || src.model || "").trim());
      if (addonSupervisor) return hasAgent;
      return Boolean(src.base_url && src.has_key && hasAgent);
    }
    if (src.id === "ollama") return Boolean(src.base_url && (src._fromServer || src.model || src.has_key));
    return Boolean(src.has_key);
  }

  function extractConfirmMode(resOrErr) {
    if (!resOrErr || typeof resOrErr !== "object") return "";
    if (resOrErr.confirm_mode === "need_ai_pin" || resOrErr.error === "need_ai_pin" || resOrErr.error === "can_dat_pin" || resOrErr.code === "can_dat_pin" || resOrErr.code === "need_ai_pin") {
      return "need_ai_pin";
    }
    if (resOrErr.status === 403 || (resOrErr.error && CONFIRM_ERROR_CODES[resOrErr.error])) {
      return String(resOrErr.confirm_mode || "password");
    }
    return "";
  }

  async function callApiWith(fn) {
    try {
      return await fn();
    } catch (e) {
      if (e && (e.message === "chua_dang_nhap_app" || e.message === "privacy_locked")) throw e;
      return {
        error: (e && (e.error || e.message)) || "Lỗi kết nối máy chủ",
        status: e && e.status,
        code: e && e.code,
        confirm_mode: e && e.confirm_mode,
      };
    }
  }

  function callApiSafe(ctx, path, method, body) {
    return callApiWith(() => ctx.api(path, method, body));
  }

  function closeModalCleanup(dlg, onKey) {
    if (typeof document !== "undefined" && onKey) {
      document.removeEventListener("keydown", onKey, true);
    }
    if (dlg && typeof dlg.remove === "function") dlg.remove();
  }

  function promptConfirm(ctx, confirmMode, title) {
    const h = ctx.h;
    const old = typeof document !== "undefined" ? document.getElementById("ai-confirm-dlg") : null;
    if (old) {
      if (typeof old._cancel === "function") old._cancel();
      else if (typeof old.remove === "function") old.remove();
    }

    const isCreatePin = confirmMode === "need_ai_pin";
    return new Promise((resolve) => {
      let settled = false;
      const errEl = h("p", { class: "report-err", role: "alert" });
      let primaryInput = null;
      let secondaryInput = null;
      let busy = false;

      const finish = (val) => {
        if (settled) return;
        settled = true;
        closeModalCleanup(dlg, onKey);
        resolve(val);
      };

      const cancelBtn = h("button", { type: "button", class: "btn", onclick: () => finish(null) }, "Huỷ");
      const okBtn = h("button", { type: "button", class: "btn primary" }, isCreatePin ? "Tạo PIN & Tiếp tục" : "Xác nhận");

      const submit = async () => {
        if (busy || settled) return;
        errEl.textContent = "";
        if (isCreatePin) {
          const pin1 = String((primaryInput && primaryInput.value) || "");
          const pin2 = String((secondaryInput && secondaryInput.value) || "");
          if (pin1.length < 4 || pin1.length > 32) {
            errEl.textContent = "PIN tự động hoá phải từ 4 đến 32 ký tự.";
            if (primaryInput && primaryInput.focus) primaryInput.focus();
            return;
          }
          if (pin1 !== pin2) {
            errEl.textContent = "Hai lần nhập PIN không khớp.";
            if (secondaryInput && secondaryInput.focus) secondaryInput.focus();
            return;
          }
          busy = true;
          okBtn.disabled = true;
          const res = await callApiSafe(ctx, "/api/ai/pin", "POST", { pin: pin1 });
          busy = false;
          okBtn.disabled = false;
          if (res && res.error) {
            errEl.textContent = String(res.error);
            return;
          }
          finish(pin1);
          return;
        }
        const secret = String((primaryInput && primaryInput.value) || "");
        if (!secret) {
          errEl.textContent = "Vui lòng nhập mật khẩu app hoặc PIN.";
          if (primaryInput && primaryInput.focus) primaryInput.focus();
          return;
        }
        finish(secret);
      };

      okBtn.addEventListener("click", submit);

      const onKey = (e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          if (e.stopPropagation) e.stopPropagation();
          finish(null);
        } else if (e.key === "Enter" && e.target !== cancelBtn) {
          e.preventDefault();
          if (e.stopPropagation) e.stopPropagation();
          submit();
        }
      };

      let fields;
      if (isCreatePin) {
        primaryInput = h("input", {
          id: "ai-pin-1",
          type: "password",
          autocomplete: "new-password",
          placeholder: "PIN mới (4–32 ký tự)",
        });
        secondaryInput = h("input", {
          id: "ai-pin-2",
          type: "password",
          autocomplete: "new-password",
          placeholder: "Nhập lại PIN",
        });
        fields = [
          h("p", { class: "report-note" }, "Phiên này chưa đặt mật khẩu app hoặc PIN. Tạo PIN tự động hoá để bảo vệ khoá AI và cấu hình nhạy cảm."),
          h("div", { class: "field" }, h("label", { for: "ai-pin-1" }, "Mã PIN tự động hoá"), primaryInput),
          h("div", { class: "field" }, h("label", { for: "ai-pin-2" }, "Nhập lại mã PIN"), secondaryInput),
        ];
      } else {
        primaryInput = h("input", {
          id: "ai-confirm-input",
          type: "password",
          autocomplete: "current-password",
          placeholder: "Mật khẩu app hoặc PIN",
        });
        fields = [
          h("p", { class: "report-note" }, "Nhập mật khẩu app hoặc PIN để xác nhận thao tác nhạy cảm."),
          h("div", { class: "field" }, h("label", { for: "ai-confirm-input" }, "Mật khẩu / PIN"), primaryInput),
        ];
      }

      const dlg = h("div", {
        id: "ai-confirm-dlg",
        class: "fwd-dlg",
        role: "dialog",
        "aria-modal": "true",
        "aria-label": title || "Xác nhận",
        onclick: (e) => {
          if (e.target === dlg) finish(null);
        },
      },
      h("div", { class: "fwd-box" },
        h("div", { class: "fwd-t" }, title || (isCreatePin ? "Tạo PIN tự động hoá" : "Xác nhận thao tác")),
        fields,
        errEl,
        h("div", { class: "wp-actions" }, cancelBtn, okBtn)));

      dlg._cancel = () => finish(null);
      if (typeof document !== "undefined" && document.body) {
        document.body.append(dlg);
        document.addEventListener("keydown", onKey, true);
      }
      if (primaryInput && typeof primaryInput.focus === "function") primaryInput.focus();
    });
  }

  function createPasswordField(ctx, opts) {
    const h = ctx.h;
    const inp = h("input", {
      id: opts.id,
      type: "password",
      autocomplete: "off",
      value: "",
      placeholder: opts.placeholder || "",
      "aria-label": opts.ariaLabel || opts.label || "Khoá API",
    });
    const eyeBtn = h("button", {
      type: "button",
      class: "btn sm ai-eye-btn",
      "aria-label": "Hiện hoặc ẩn khoá",
      "aria-pressed": "false",
      title: "Hiện hoặc ẩn khoá",
    }, makeIcon(ctx, "eye"));

    eyeBtn.addEventListener("click", () => {
      const nextText = inp.type === "password";
      inp.type = nextText ? "text" : "password";
      eyeBtn.setAttribute("aria-pressed", nextText ? "true" : "false");
      putNodes(ctx, eyeBtn, makeIcon(ctx, nextText ? "eye_off" : "eye"));
    });

    const row = h("div", { class: "field-row ai-key-row" }, inp, eyeBtn);
    return { input: inp, eyeBtn: eyeBtn, row: row };
  }

  function keyPlaceholderFor(src, def) {
    if (src && src.has_key) {
      return "Đã lưu (" + (src.key_hint || "…") + ") — để trống giữ nguyên";
    }
    return def.keyPlaceholder || "";
  }

  async function renderAiSettings(ctx) {
    const h = ctx.h;
    const raw = await ctx.api("/api/ai/sources");
    if (!raw || raw.error) {
      throw new Error((raw && raw.error) || "Không tải được cấu hình AI");
    }

    const parsed = normalizeSourcesResponse(raw);
    const sources = parsed.sources;
    const addonSupervisor = parsed.addonSupervisor;
    let defaultId = parsed.defaultId;
    let confirmModeState = parsed.confirmMode || "password";

    const byId = Object.create(null);
    const defById = Object.create(null);
    for (let i = 0; i < PLATFORM_DEFS.length; i++) defById[PLATFORM_DEFS[i].id] = PLATFORM_DEFS[i];
    for (let i = 0; i < sources.length; i++) byId[sources[i].id] = sources[i];

    let selectedId = defaultId && byId[defaultId] ? defaultId : "";
    if (!selectedId) {
      for (let i = 0; i < sources.length; i++) {
        if (isSourceConfigured(sources[i], addonSupervisor)) {
          selectedId = sources[i].id;
          break;
        }
      }
    }
    if (!selectedId) selectedId = "gemini";

    const cardCtrls = Object.create(null);
    const loadedModelsById = Object.create(null);

    const platCards = {};
    const testBtn = h("button", { id: "ai-test-btn", type: "button", class: "btn primary" }, makeIcon(ctx, "bolt"), " Kiểm tra kết nối AI");
    const testResultEl = h("div", { id: "ai-test-result", class: "ai-test-result", hidden: true });

    const modelRowWrap = h("div", { class: "ai-model-wrap" });

    function populateModelSelect(selectEl, models, currentVal) {
      const opts = [h("option", { value: "" }, "-- Chọn model hoặc gõ tay --")];
      const seen = Object.create(null);
      const list = Array.isArray(models) ? models : [];
      for (let i = 0; i < list.length; i++) {
        const m = String(list[i] || "").trim();
        if (!m || seen[m]) continue;
        seen[m] = true;
        opts.push(h("option", { value: m, selected: m === currentVal }, m));
      }
      if (currentVal && !seen[currentVal]) {
        opts.push(h("option", { value: currentVal, selected: true }, currentVal));
      }
      putNodes(ctx, selectEl, opts);
      selectEl.value = currentVal || "";
    }

    function applyResolvedBaseUrl(targetId, startUrl, resolvedUrl, persistToSrc) {
      const ctrl = cardCtrls[targetId];
      const src = byId[targetId];
      const def = defById[targetId];
      if (!ctrl || !src || !def) return;
      if (isHaSource(def) || isHaSource(src)) return;
      const clean = typeof resolvedUrl === "string" ? resolvedUrl.trim().replace(/\/+$/, "") : "";
      if (!clean) return;
      if (ctrl.urlInput && ctrl.urlInput.value.trim() === startUrl) {
        ctrl.urlInput.value = clean;
      }
      if (persistToSrc && src.base_url === startUrl) {
        src.base_url = clean;
      }
    }

    function syncSelectedModelRow() {
      const src = byId[selectedId];
      const ctrl = cardCtrls[selectedId];
      if (!src || !ctrl) return;

      if (isHaSource(src)) {
        const agentIn = h("input", {
          id: "ai-ha-agent-input",
          type: "text",
          value: ctrl.agentInput ? ctrl.agentInput.value : (src.agent_id || src.model || ""),
          placeholder: defById.home_assistant.agentPlaceholder,
          "aria-label": "Home Assistant agent_id",
        });
        agentIn.addEventListener("input", () => {
          if (ctrl.agentInput) ctrl.agentInput.value = agentIn.value;
        });
        ctrl.topAgentInput = agentIn;
        putNodes(ctx, modelRowWrap,
          h("div", { class: "field ai-model-field" },
            h("label", { for: "ai-ha-agent-input" }, "Agent sử dụng (agent_id)"),
            agentIn,
            h("p", { class: "inote" }, "Không dùng conversation.home_assistant (tránh agent mặc định tự bật/tắt thiết bị).")));
        return;
      }

      const curModel = ctrl.modelInput ? ctrl.modelInput.value : (src.model || "");
      const modelSelect = h("select", { id: "ai-model-select", "aria-label": "Danh sách model AI" });
      populateModelSelect(modelSelect, loadedModelsById[selectedId] || [], curModel);

      const modelInput = h("input", {
        id: "ai-model-input",
        type: "text",
        value: curModel,
        placeholder: defById[selectedId].modelPlaceholder || "Nhập tên model…",
        "aria-label": "Tên model AI sử dụng",
      });

      const loadBtn = h("button", { id: "ai-load-models-btn", type: "button", class: "btn sm" }, "Tải model");

      modelSelect.addEventListener("change", () => {
        if (modelSelect.value) {
          modelInput.value = modelSelect.value;
          if (ctrl.modelInput) ctrl.modelInput.value = modelSelect.value;
        }
      });
      modelInput.addEventListener("input", () => {
        if (ctrl.modelInput) ctrl.modelInput.value = modelInput.value;
        modelSelect.value = modelInput.value;
      });
      loadBtn.addEventListener("click", async () => {
        const targetId = selectedId;
        const targetCtrl = cardCtrls[targetId];
        const targetSrc = byId[targetId];
        const startUrl = targetCtrl && targetCtrl.urlInput ? targetCtrl.urlInput.value.trim() : ((targetSrc && targetSrc.base_url) || "");
        const payload = buildDraftOrSavedPayload(targetId);
        const isSavedProbe = !hasOwn(payload, "base_url");

        loadBtn.disabled = true;
        const res = await runWithOptionalConfirm(ctx, "/api/ai/models", "POST", payload, "Xác nhận tải danh sách model", (m) => { confirmModeState = m; }, () => confirmModeState);
        loadBtn.disabled = false;
        if (!res) return;
        if (res.error) {
          if (ctx.toast) ctx.toast("Không tải được model: " + res.error, 4500);
          return;
        }
        if (!isSavedProbe || res.resolved_base_url_persisted !== false) {
          applyResolvedBaseUrl(targetId, startUrl, res.resolved_base_url, isSavedProbe);
        }
        const models = Array.isArray(res.models) ? res.models : [];
        loadedModelsById[targetId] = models;
        if (selectedId === targetId && targetCtrl && targetCtrl.topModelSelect) {
          populateModelSelect(targetCtrl.topModelSelect, models, targetCtrl.topModelInput ? targetCtrl.topModelInput.value.trim() : "");
        }
        if (ctx.toast) ctx.toast("Đã tải " + models.length + " model");
      });

      ctrl.topModelSelect = modelSelect;
      ctrl.topModelInput = modelInput;

      putNodes(ctx, modelRowWrap,
        h("div", { class: "field ai-model-field" },
          h("label", { for: "ai-model-select" }, "Mô hình (Model) sử dụng"),
          h("div", { class: "field-row ai-model-row" }, modelSelect, loadBtn),
          modelInput));
    }

    function updatePlatformCardsUi() {
      for (let i = 0; i < PLATFORM_DEFS.length; i++) {
        const id = PLATFORM_DEFS[i].id;
        const src = byId[id];
        const card = platCards[id];
        if (!card || !src) continue;
        const isSel = id === selectedId;
        const isDef = id === defaultId;
        card.setAttribute("aria-pressed", isSel ? "true" : "false");
        if (card.classList && card.classList.toggle) {
          card.classList.toggle("is-selected", isSel);
          card.classList.toggle("is-default", isDef);
        } else {
          card.className = "ai-plat-card" + (isSel ? " is-selected" : "") + (isDef ? " is-default" : "");
        }
      }
      syncSelectedModelRow();
    }

    function buildDraftOrSavedPayload(id) {
      const src = byId[id];
      const def = defById[id];
      const ctrl = cardCtrls[id];
      const baseUrl = ctrl && ctrl.urlInput ? ctrl.urlInput.value.trim() : (src.base_url || "");
      const apiKey = ctrl && ctrl.keyInput ? ctrl.keyInput.value.trim() : "";
      const model = ctrl && ctrl.modelInput ? ctrl.modelInput.value.trim() : (src.model || "");
      const agentId = ctrl && ctrl.agentInput ? ctrl.agentInput.value.trim() : (src.agent_id || "");

      const isHa = isHaSource(def) || isHaSource(src);
      const sameUrl = baseUrl === (src.base_url || "");
      const sameModel = isHa ? (agentId === (src.agent_id || src.model || "")) : (model === (src.model || ""));
      if (isSourceConfigured(src, addonSupervisor) && sameUrl && !apiKey) {
        if (sameModel) return { source_id: id };
        if (!isHa) {
          return model ? { source_id: id, model } : { source_id: id };
        }
      }
      const payload = {
        source_id: id,
        type: def.type,
        name: src.name,
        base_url: baseUrl,
      };
      if (isHa) {
        payload.agent_id = agentId;
      } else {
        payload.model = model;
      }
      if (apiKey) payload.api_key = apiKey;
      return payload;
    }

    async function runWithOptionalConfirm(ctxObj, path, method, payload, title, setMode, getMode) {
      let res = await callApiSafe(ctxObj, path, method, payload);
      const neededMode = extractConfirmMode(res);
      if (neededMode) {
        const finalMode = neededMode === "need_ai_pin" ? "need_ai_pin" : (getMode() === "need_ai_pin" ? "need_ai_pin" : neededMode);
        const secret = await promptConfirm(ctxObj, finalMode, title);
        if (secret == null) return null;
        if (finalMode === "need_ai_pin") setMode("pin");
        res = await callApiSafe(ctxObj, path, method, Object.assign({}, payload, { confirm: secret }));
      }
      return res;
    }

    async function dispatchConfirmed(ctxObj, path, method, payload, secret) {
      if (typeof payload === "function") {
        const built = payload(secret);
        if (typeof FormData !== "undefined" && built instanceof FormData && typeof ctxObj.apiForm === "function") {
          return callApiWith(() => ctxObj.apiForm(path, built));
        }
        const body = (built && typeof built === "object") ? Object.assign({}, built) : {};
        if (!hasOwn(body, "confirm")) body.confirm = secret;
        return callApiSafe(ctxObj, path, method, body);
      }
      return callApiSafe(ctxObj, path, method, Object.assign({}, payload, { confirm: secret }));
    }

    async function runWithRequiredConfirm(ctxObj, path, method, payload, title) {
      let mode = confirmModeState || "password";
      let secret = await promptConfirm(ctxObj, mode, title);
      if (secret == null) return null;
      if (mode === "need_ai_pin") confirmModeState = "pin";

      let res = await dispatchConfirmed(ctxObj, path, method, payload, secret);
      const retryMode = extractConfirmMode(res);
      if (retryMode) {
        if (retryMode === "need_ai_pin") confirmModeState = "need_ai_pin";
        else if (ctxObj.toast && res.error) ctxObj.toast(String(res.error), 4000);
        secret = await promptConfirm(ctxObj, retryMode === "need_ai_pin" ? "need_ai_pin" : (confirmModeState || retryMode), title);
        if (secret == null) return null;
        if (retryMode === "need_ai_pin") confirmModeState = "pin";
        res = await dispatchConfirmed(ctxObj, path, method, payload, secret);
      }
      return res;
    }

    testBtn.addEventListener("click", async () => {
      const targetId = selectedId;
      const targetCtrl = cardCtrls[targetId];
      const targetSrc = byId[targetId];
      const startUrl = targetCtrl && targetCtrl.urlInput ? targetCtrl.urlInput.value.trim() : ((targetSrc && targetSrc.base_url) || "");
      const payload = buildDraftOrSavedPayload(targetId);
      const isSavedProbe = !hasOwn(payload, "base_url");

      testBtn.disabled = true;
      testResultEl.hidden = false;
      testResultEl.className = "ai-test-result notice";
      putNodes(ctx, testResultEl, h("span", {}, "Đang kiểm tra kết nối AI…"));

      const res = await runWithOptionalConfirm(
        ctx,
        "/api/ai/test",
        "POST",
        payload,
        "Xác nhận kiểm tra nguồn AI nháp",
        (m) => { confirmModeState = m; },
        () => confirmModeState
      );
      testBtn.disabled = false;
      if (!res) {
        testResultEl.hidden = true;
        return;
      }

      if (res.ok) {
        if (!isSavedProbe || res.resolved_base_url_persisted !== false) {
          applyResolvedBaseUrl(targetId, startUrl, res.resolved_base_url, isSavedProbe);
        }
        testResultEl.className = "ai-test-result notice ok";
        const parts = ["Kết nối thành công"];
        if (res.latency_ms != null) parts.push(res.latency_ms + " ms");
        if (Array.isArray(res.models)) parts.push(res.models.length + " model");
        if (res.http_status) parts.push("HTTP " + res.http_status);
        putNodes(ctx, testResultEl, h("strong", {}, parts[0]), parts.length > 1 ? h("span", {}, " · " + parts.slice(1).join(" · ")) : null);
        if (Array.isArray(res.models) && res.models.length) {
          loadedModelsById[targetId] = res.models;
          if (selectedId === targetId && targetCtrl && targetCtrl.topModelSelect) {
            populateModelSelect(targetCtrl.topModelSelect, res.models, targetCtrl.topModelInput ? targetCtrl.topModelInput.value.trim() : "");
          }
        }
      } else {
        testResultEl.className = "ai-test-result notice bad";
        const errBits = [];
        if (res.step) errBits.push("Bước: " + res.step);
        if (res.error_code) errBits.push("Mã lỗi: " + res.error_code);
        else if (res.error) errBits.push(String(res.error));
        if (res.http_status) errBits.push("HTTP " + res.http_status);
        if (res.latency_ms != null) errBits.push(res.latency_ms + " ms");
        putNodes(ctx, testResultEl,
          h("strong", {}, "Kiểm tra thất bại"),
          errBits.length ? h("span", {}, " · " + errBits.join(" · ")) : null);
      }
    });

    const platGrid = h("div", { class: "ai-plat-grid" }, PLATFORM_DEFS.map((def) => {
      const src = byId[def.id];
      const dotCls = src.state === "paused"
        ? "ai-dot paused"
        : (isSourceConfigured(src, addonSupervisor) ? "ai-dot ok" : "ai-dot");
      const scopeText = src.is_lan ? "Trong LAN" : "Ngoài Internet";
      const btn = h("button", {
        type: "button",
        class: "ai-plat-card",
        "data-source-id": def.id,
        "aria-pressed": def.id === selectedId ? "true" : "false",
        onclick: async () => {
          selectedId = def.id;
          updatePlatformCardsUi();
          if (!isSourceConfigured(src, addonSupervisor)) {
            if (ctx.toast) ctx.toast("Nguồn " + def.name + " chưa cấu hình — điền thông tin bên dưới rồi bấm Lưu.");
            const ctrl = cardCtrls[def.id];
            const focusTarget = ctrl && (ctrl.keyInput || ctrl.urlInput || ctrl.agentInput);
            if (focusTarget && typeof focusTarget.focus === "function") focusTarget.focus();
            return;
          }
          const res = await runWithOptionalConfirm(
            ctx,
            "/api/ai/default",
            "POST",
            { source_id: def.id },
            "Xác nhận đổi nền tảng AI mặc định",
            (m) => { confirmModeState = m; },
            () => confirmModeState
          );
          if (!res) return;
          if (res.error) {
            if (ctx.toast) ctx.toast("Không đổi được mặc định: " + res.error, 4500);
            return;
          }
          defaultId = def.id;
          updatePlatformCardsUi();
          if (ctx.toast) ctx.toast("Đã chọn nền tảng mặc định: " + def.name);
        },
      },
      h("div", { class: "ai-plat-top" },
        h("span", { class: "ai-plat-name" }, def.name),
        h("span", { class: dotCls, "aria-label": src.state === "paused" ? "Đang tạm dừng" : (isSourceConfigured(src, addonSupervisor) ? "Đã cấu hình" : "Chưa cấu hình") })),
      h("div", { class: "ai-plat-desc" }, def.shortDesc),
      h("span", { class: "pill ai-scope-pill" + (src.is_lan ? " ok" : "") }, scopeText));

      platCards[def.id] = btn;
      return btn;
    }));

    const block1 = makeSection(ctx, "ai-default-card", "Nền tảng AI mặc định",
      h("div", { class: "ai-default-head" },
        h("p", { class: "inote" }, "Đồng bộ với Trợ lý AI trong chat để tóm tắt, dịch thuật và gợi ý trả lời."),
        testBtn),
      platGrid,
      modelRowWrap,
      testResultEl);

    const sourceCards = PLATFORM_DEFS.map((def) => {
      const src = byId[def.id];
      const ctrl = {};
      cardCtrls[def.id] = ctrl;
      const bodyKids = [];

      if (def.linkUrl) {
        bodyKids.push(h("div", { class: "ai-src-link-row" },
          h("a", { href: def.linkUrl, target: "_blank", rel: "noopener noreferrer", class: "ai-ext-link" }, def.linkLabel + " ↗")));
      }
      if (def.note) {
        bodyKids.push(h("p", { class: "inote" }, def.note));
      }

      if (def.id === "home_assistant") {
        if (addonSupervisor) {
          bodyKids.push(h("div", { class: "notice" }, "Add-on dùng token Supervisor, không cần nhập khoá"));
        } else {
          const haUrlIn = h("input", {
            id: "ai-src-url-" + def.id,
            type: "url",
            value: src.base_url || "",
            placeholder: def.urlPlaceholder,
          });
          ctrl.urlInput = haUrlIn;
          bodyKids.push(h("div", { class: "field" }, h("label", { for: "ai-src-url-" + def.id }, "URL Home Assistant"), haUrlIn));

          const haKey = createPasswordField(ctx, {
            id: "ai-src-key-" + def.id,
            label: "Long-Lived Access Token",
            placeholder: keyPlaceholderFor(src, def),
          });
          ctrl.keyInput = haKey.input;
          bodyKids.push(h("div", { class: "field" }, h("label", { for: "ai-src-key-" + def.id }, "Long-Lived Access Token"), haKey.row));
        }

        const agentIn = h("input", {
          id: "ai-src-agent-" + def.id,
          type: "text",
          value: src.agent_id || src.model || "",
          placeholder: def.agentPlaceholder,
        });
        agentIn.addEventListener("input", () => {
          if (ctrl.topAgentInput) ctrl.topAgentInput.value = agentIn.value;
        });
        ctrl.agentInput = agentIn;
        bodyKids.push(h("div", { class: "field" },
          h("label", { for: "ai-src-agent-" + def.id }, "Agent ID"),
          agentIn,
          h("p", { class: "inote" }, "Không dùng conversation.home_assistant (Agent mặc định có thể chạy lệnh thiết bị).")));
      } else {
        if (def.id === "custom" || def.id === "ollama") {
          const urlIn = h("input", {
            id: "ai-src-url-" + def.id,
            type: "url",
            value: src.base_url || "",
            placeholder: def.urlPlaceholder,
          });
          ctrl.urlInput = urlIn;
          bodyKids.push(h("div", { class: "field" },
            h("label", { for: "ai-src-url-" + def.id }, def.id === "ollama" ? "Endpoint" : "Base URL"),
            urlIn));
        } else {
          const urlIn = h("input", {
            id: "ai-src-url-" + def.id,
            type: "url",
            value: src.base_url || def.defaultBaseUrl,
            placeholder: def.defaultBaseUrl,
          });
          ctrl.urlInput = urlIn;
          bodyKids.push(h("details", { class: "ai-adv" },
            h("summary", {}, "Nâng cao: Base URL"),
            h("div", { class: "field" }, h("label", { for: "ai-src-url-" + def.id }, "Base URL"), urlIn)));
        }

        const keyField = createPasswordField(ctx, {
          id: "ai-src-key-" + def.id,
          label: "API Key",
          placeholder: keyPlaceholderFor(src, def),
        });
        ctrl.keyInput = keyField.input;
        bodyKids.push(h("div", { class: "field" }, h("label", { for: "ai-src-key-" + def.id }, "API Key"), keyField.row));

        const modelIn = h("input", {
          id: "ai-src-model-" + def.id,
          type: "text",
          value: src.model || "",
          placeholder: def.modelPlaceholder,
        });
        modelIn.addEventListener("input", () => {
          if (selectedId === def.id) {
            if (ctrl.topModelInput) ctrl.topModelInput.value = modelIn.value;
            if (ctrl.topModelSelect) ctrl.topModelSelect.value = modelIn.value;
          }
        });
        ctrl.modelInput = modelIn;
        bodyKids.push(h("div", { class: "field" }, h("label", { for: "ai-src-model-" + def.id }, "Model mặc định"), modelIn));
      }

      const saveBtn = h("button", { type: "button", class: "btn primary sm ai-save-btn" }, "Lưu");
      saveBtn.addEventListener("click", async () => {
        const body = { type: def.type, name: src.name };
        if (def.id === "home_assistant") {
          const agentVal = ctrl.agentInput ? ctrl.agentInput.value.trim() : "";
          if (!agentVal) {
            if (ctx.toast) ctx.toast("Vui lòng nhập agent_id cho Home Assistant.", 4000);
            return;
          }
          if (agentVal === "conversation.home_assistant") {
            if (ctx.toast) ctx.toast("Không dùng conversation.home_assistant vì lý do an toàn.", 5000);
            return;
          }
          body.agent_id = agentVal;
          if (!addonSupervisor) {
            body.base_url = ctrl.urlInput ? ctrl.urlInput.value.trim() : "";
            const keyVal = ctrl.keyInput ? ctrl.keyInput.value.trim() : "";
            if (keyVal) body.api_key = keyVal;
          }
        } else {
          let urlVal = ctrl.urlInput ? ctrl.urlInput.value.trim() : def.defaultBaseUrl;
          if (def.id === "ollama" && !urlVal) urlVal = def.defaultBaseUrl;
          if (!urlVal) {
            if (ctx.toast) ctx.toast("Vui lòng nhập Base URL.", 4000);
            return;
          }
          body.base_url = urlVal;
          body.model = ctrl.modelInput ? ctrl.modelInput.value.trim() : "";
          const keyVal = ctrl.keyInput ? ctrl.keyInput.value.trim() : "";
          if (keyVal) body.api_key = keyVal;
        }

        saveBtn.disabled = true;
        const res = await runWithRequiredConfirm(ctx, "/api/ai/sources/" + encodeURIComponent(def.id), "PUT", body, "Xác nhận lưu " + def.name);
        saveBtn.disabled = false;
        if (!res) return;
        if (res.error) {
          if (ctx.toast) ctx.toast("Lưu lỗi: " + res.error, 5000);
          return;
        }
        Object.assign(src, res, {
          type: normalizeSourceType(res.type, def.type),
          _fromServer: true,
        });
        if (ctrl.keyInput) {
          ctrl.keyInput.value = "";
          ctrl.keyInput.placeholder = keyPlaceholderFor(src, def);
        }
        if (ctx.toast) ctx.toast("Đã lưu cấu hình " + def.name);
        if (typeof ctx.renderSettings === "function") ctx.renderSettings("set-ai");
      });

      const actionKids = [saveBtn];
      if (src.has_key && !(def.id === "home_assistant" && addonSupervisor)) {
        const clearBtn = h("button", { type: "button", class: "btn sm danger ai-clear-key-btn" }, "Xoá khoá");
        clearBtn.addEventListener("click", async () => {
          clearBtn.disabled = true;
          const res = await runWithRequiredConfirm(
            ctx,
            "/api/ai/sources/" + encodeURIComponent(def.id),
            "PUT",
            { type: def.type, name: src.name, clear_key: true },
            "Xác nhận xoá khoá " + def.name
          );
          clearBtn.disabled = false;
          if (!res) return;
          if (res.error) {
            if (ctx.toast) ctx.toast("Xoá khoá lỗi: " + res.error, 5000);
            return;
          }
          src.has_key = false;
          src.key_hint = "";
          if (ctrl.keyInput) {
            ctrl.keyInput.value = "";
            ctrl.keyInput.placeholder = keyPlaceholderFor(src, def);
          }
          if (ctx.toast) ctx.toast("Đã xoá khoá " + def.name);
          if (typeof ctx.renderSettings === "function") ctx.renderSettings("set-ai");
        });
        actionKids.push(clearBtn);
      }

      const card = makeSection(ctx, "ai-src-" + def.id, def.cardTitle,
        bodyKids,
        h("div", { class: "field-row ai-src-actions" }, actionKids));
      card.setAttribute("data-source-id", def.id);
      return card;
    });

    updatePlatformCardsUi();

    const activeSubTab = (ctx.S && ctx.S.aiSubTab === "autoreply") ? "autoreply" : "sources";
    const sourcesPanel = h("div", { id: "ai-sources-panel", hidden: activeSubTab !== "sources" },
      block1,
      h("div", { class: "ai-src-list" }, sourceCards));
    const autoReplyPanel = h("div", { id: "ai-autoreply-panel", hidden: activeSubTab !== "autoreply" });

    let tabSourcesBtn = null;
    let tabAutoReplyBtn = null;
    let autoReplyLoaded = false;

    async function activateSubTab(nextTab) {
      const tab = nextTab === "autoreply" ? "autoreply" : "sources";
      if (ctx.S) ctx.S.aiSubTab = tab;
      if (tabSourcesBtn) {
        tabSourcesBtn.setAttribute("aria-selected", tab === "sources" ? "true" : "false");
        if (tabSourcesBtn.classList && tabSourcesBtn.classList.toggle) {
          tabSourcesBtn.classList.toggle("is-active", tab === "sources");
        } else {
          tabSourcesBtn.className = "ai-subtab" + (tab === "sources" ? " is-active" : "");
        }
      }
      if (tabAutoReplyBtn) {
        tabAutoReplyBtn.setAttribute("aria-selected", tab === "autoreply" ? "true" : "false");
        if (tabAutoReplyBtn.classList && tabAutoReplyBtn.classList.toggle) {
          tabAutoReplyBtn.classList.toggle("is-active", tab === "autoreply");
        } else {
          tabAutoReplyBtn.className = "ai-subtab" + (tab === "autoreply" ? " is-active" : "");
        }
      }
      sourcesPanel.hidden = tab !== "sources";
      autoReplyPanel.hidden = tab !== "autoreply";

      if (tab === "autoreply" && !autoReplyLoaded) {
        autoReplyLoaded = true;
        if (typeof window !== "undefined" && window.RaloAiAutoReply && typeof window.RaloAiAutoReply.renderAutoReplyPanel === "function") {
          try {
            await window.RaloAiAutoReply.renderAutoReplyPanel(ctx, {
              targetEl: autoReplyPanel,
              sources: sources,
              confirmModeState: confirmModeState,
              runWithRequiredConfirm: (path, method, body, title) => runWithRequiredConfirm(ctx, path, method, body, title),
            });
          } catch (err) {
            autoReplyLoaded = false;
            const retryBtn = h("button", {
              id: "ai-ar-retry-btn",
              type: "button",
              class: "btn sm",
              onclick: () => activateSubTab("autoreply"),
            }, "Thử lại");
            putNodes(ctx, autoReplyPanel,
              h("div", { class: "notice bad ai-ar-load-err" },
                h("p", {}, "Không tải được mục Tự trả lời: " + String((err && err.message) || err || "Lỗi không rõ")),
                retryBtn));
          }
        } else {
          autoReplyLoaded = false;
          putNodes(ctx, autoReplyPanel, h("p", { class: "notice bad" }, "Không tải được mô-đun AI tự trả lời."));
        }
      }
    }

    tabSourcesBtn = h("button", {
      id: "ai-tab-sources",
      type: "button",
      role: "tab",
      class: "ai-subtab" + (activeSubTab === "sources" ? " is-active" : ""),
      "data-ai-tab": "sources",
      "aria-selected": activeSubTab === "sources" ? "true" : "false",
      onclick: () => activateSubTab("sources"),
    }, "Nguồn AI & API Keys");

    tabAutoReplyBtn = h("button", {
      id: "ai-tab-autoreply",
      type: "button",
      role: "tab",
      class: "ai-subtab" + (activeSubTab === "autoreply" ? " is-active" : ""),
      "data-ai-tab": "autoreply",
      "aria-selected": activeSubTab === "autoreply" ? "true" : "false",
      onclick: () => activateSubTab("autoreply"),
    }, "Tự trả lời");

    const subTabBar = h("div", { class: "ai-subtabs", role: "tablist", "aria-label": "Mục cài đặt AI" },
      tabSourcesBtn,
      tabAutoReplyBtn);

    if (activeSubTab === "autoreply") {
      await activateSubTab("autoreply");
    }

    return h("div", { id: "set-ai", class: "ai-settings" },
      h("div", { class: "ai-settings-hdr" },
        h("h2", {}, "AI & API Keys"),
        h("p", { class: "inote" }, "Cấu hình khoá kết nối Gemini, OpenAI, Máy chủ riêng, Ollama và Home Assistant.")),
      subTabBar,
      autoReplyPanel,
      sourcesPanel);
  }

  let _menuEl = null;
  let _menuCleanup = null;

  function closeFeaturesMenu() {
    if (_menuCleanup) {
      _menuCleanup();
      _menuCleanup = null;
    }
    if (_menuEl) {
      if (typeof _menuEl.remove === "function") _menuEl.remove();
      _menuEl = null;
    }
    if (typeof document !== "undefined") {
      const stray = document.getElementById("features-menu");
      if (stray && typeof stray.remove === "function") stray.remove();
    }
  }

  function openAboutDialog(ctx) {
    const h = ctx.h;
    const old = typeof document !== "undefined" ? document.getElementById("about-ralo-dlg") : null;
    if (old && typeof old.remove === "function") old.remove();

    const st = (ctx.S && ctx.S.status) ? ctx.S.status : null;
    const versionText = (st && st.version) ? String(st.version) : "Chưa rõ";
    const loginText = st ? (st.login ? "Đã đăng nhập" : "Chưa đăng nhập") : "Chưa có thông tin";
    let wsText = "Chưa có thông tin";
    if (st && st.ws) {
      if (st.ws.active || st.ws.state === "connected") wsText = "Đang kết nối (WebSocket)";
      else if (st.ws.state) wsText = String(st.ws.state);
    }

    let settled = false;
    const close = () => {
      if (settled) return;
      settled = true;
      closeModalCleanup(dlg, onKey);
    };
    const onKey = (e) => {
      if (e.key === "Escape") {
        e.preventDefault();
        if (e.stopPropagation) e.stopPropagation();
        close();
      }
    };

    const dlg = h("div", {
      id: "about-ralo-dlg",
      class: "fwd-dlg",
      role: "dialog",
      "aria-modal": "true",
      "aria-label": "Giới thiệu Ralo",
      onclick: (e) => {
        if (e.target === dlg) close();
      },
    },
    h("div", { class: "fwd-box" },
      h("div", { class: "fwd-t" }, "Giới thiệu Ralo"),
      h("dl", { class: "kv" },
        h("dt", {}, "Phiên bản"),
        h("dd", {}, versionText),
        h("dt", {}, "Phiên Zalo"),
        h("dd", {}, loginText),
        h("dt", {}, "Kết nối"),
        h("dd", {}, wsText)),
      h("div", { class: "wp-actions" },
        h("button", { type: "button", class: "btn primary", onclick: close }, "Đóng"))));

    if (typeof document !== "undefined" && document.body) {
      document.body.append(dlg);
      document.addEventListener("keydown", onKey, true);
    }
  }

  function openFeaturesMenu(ctx, anchorEl) {
    const existing = _menuEl || (typeof document !== "undefined" ? document.getElementById("features-menu") : null);
    if (existing && existing.isConnected !== false) {
      closeFeaturesMenu();
      return null;
    }
    closeFeaturesMenu();
    if (ctx && typeof ctx.closePop === "function") ctx.closePop();

    const h = ctx.h;
    const S = (ctx && ctx.S) || {};

    function makeItem(opts) {
      const cls = "func-menu-item" + (opts.active ? " is-active" : "");
      const btn = h("button", {
        type: "button",
        role: "menuitem",
        class: cls,
        "aria-current": opts.active ? "page" : null,
        onclick: () => {
          opts.run();
        },
      },
      makeIcon(ctx, opts.icon),
      h("span", { class: "func-menu-lbl" }, opts.label),
      opts.badge || null);
      return btn;
    }

    const menuItems = [
      makeItem({
        label: "AI Assistant",
        icon: "sparkles",
        active: S.tab === "settings" && S.setSec === "ai",
        run: () => {
          closeFeaturesMenu();
          if (ctx.openSettings) ctx.openSettings("ai");
        },
      }),
      makeItem({
        label: "Tự động hoá",
        icon: "workflow",
        active: S.tab === "settings" && S.setSec === "ai" && S.aiSubTab === "autoreply",
        run: () => {
          closeFeaturesMenu();
          if (ctx.S) ctx.S.aiSubTab = "autoreply";
          if (ctx.openSettings) ctx.openSettings("ai");
        },
      }),
      h("hr"),
      makeItem({
        label: "Giới thiệu",
        icon: "info",
        active: false,
        run: () => {
          closeFeaturesMenu();
          openAboutDialog(ctx);
        },
      }),
    ];

    const menu = h("div", {
      id: "features-menu",
      class: "pop func-menu",
      role: "menu",
      "aria-label": "Chức năng",
    },
    h("div", { class: "func-menu-hdr" }, "CHỨC NĂNG"),
    menuItems);

    if (typeof document !== "undefined" && document.body) {
      document.body.append(menu);
    }
    _menuEl = menu;

    // Position neatly next to anchorEl within viewport
    const winW = (typeof window !== "undefined" && Number(window.innerWidth)) || 1280;
    const winH = (typeof window !== "undefined" && Number(window.innerHeight)) || 800;
    const rect = (anchorEl && typeof anchorEl.getBoundingClientRect === "function")
      ? anchorEl.getBoundingClientRect()
      : { left: 8, right: 64, top: 80, bottom: 120 };
    const menuW = Number(menu.offsetWidth) || 240;
    const menuH = Number(menu.offsetHeight) || 420;
    const isPhone = typeof document !== "undefined" && document.documentElement && document.documentElement.dataset && document.documentElement.dataset.bp === "phone";

    let left = isPhone ? rect.left : (rect.right + 8);
    if (left + menuW > winW - 8) left = Math.max(8, rect.left - menuW - 8);
    left = Math.max(8, Math.min(left, winW - menuW - 8));

    let top = isPhone ? (rect.top - menuH - 8) : rect.top;
    if (top + menuH > winH - 8) top = winH - menuH - 8;
    top = Math.max(8, top);

    menu.style.left = left + "px";
    menu.style.top = top + "px";

    const onKey = (e) => {
      if (e.key === "Escape") {
        e.preventDefault();
        closeFeaturesMenu();
      }
    };
    const onClick = (e) => {
      const t = e && e.target;
      if (!t) return;
      if (typeof menu.contains === "function" && menu.contains(t)) return;
      if (anchorEl && (t === anchorEl || (typeof anchorEl.contains === "function" && anchorEl.contains(t)))) return;
      closeFeaturesMenu();
    };

    if (typeof document !== "undefined") {
      document.addEventListener("keydown", onKey, true);
      document.addEventListener("click", onClick);
      _menuCleanup = () => {
        document.removeEventListener("keydown", onKey, true);
        document.removeEventListener("click", onClick);
      };
    }

    return menu;
  }

  if (typeof window !== "undefined") {
    window.RaloAiSettings = {
      renderAiSettings,
      openFeaturesMenu,
      closeFeaturesMenu,
    };
  }
})();
