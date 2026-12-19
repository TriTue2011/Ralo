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

  const ADD_PRESET_TEMPLATES = [
    {
      id: "openai_compat",
      type: "openai_compat",
      label: "OpenAI tương thích (Proxy / Máy chủ riêng / Bất kỳ)",
      defaultName: "OpenAI tương thích",
      shortDesc: "Proxy, c2a, Claude proxy, máy chủ riêng",
      baseUrl: "",
      urlPlaceholder: "http://c2a:8080/v1",
      modelPlaceholder: "vd: glm-5.3",
      keyPlaceholder: "Khoá API (tuỳ chọn nếu máy chủ không yêu cầu)",
    },
    {
      id: "gemini",
      type: "openai_compat",
      label: "Google Gemini",
      defaultName: "Google Gemini",
      shortDesc: "Nhanh & Miễn phí (Google AI Studio)",
      baseUrl: "https://generativelanguage.googleapis.com/v1beta/openai",
      urlPlaceholder: "https://generativelanguage.googleapis.com/v1beta/openai",
      modelPlaceholder: "gemini-2.5-flash",
      keyPlaceholder: "AIza...",
    },
    {
      id: "openai",
      type: "openai_compat",
      label: "OpenAI GPT",
      defaultName: "OpenAI GPT",
      shortDesc: "GPT-4o / Mini / o3",
      baseUrl: "https://api.openai.com/v1",
      urlPlaceholder: "https://api.openai.com/v1",
      modelPlaceholder: "gpt-4o-mini",
      keyPlaceholder: "sk-...",
    },
    {
      id: "ollama",
      type: "openai_compat",
      label: "Ollama Local / LAN",
      defaultName: "Ollama Local",
      shortDesc: "Chạy cục bộ / trong LAN",
      baseUrl: "http://127.0.0.1:11434/v1",
      urlPlaceholder: "http://127.0.0.1:11434/v1",
      modelPlaceholder: "qwen2.5:7b",
      keyPlaceholder: "Tuỳ chọn (để trống nếu Ollama không đặt khoá)",
    },
    {
      id: "home_assistant",
      type: "home_assistant",
      label: "Home Assistant AI",
      defaultName: "Home Assistant AI",
      shortDesc: "Conversation Agent trong nhà",
      baseUrl: "",
      urlPlaceholder: "http://homeassistant.local:8123",
      agentPlaceholder: "vd: conversation.openai_conversation",
      keyPlaceholder: "Long-Lived Access Token",
    },
  ];

  const AI_ERROR_MESSAGES = {
    ai_id_da_ton_tai: "Mã nguồn (ID) đã tồn tại (ai_id_da_ton_tai)",
    ai_id_khong_hop_le: "Mã nguồn (ID) không hợp lệ — chỉ dùng chữ cái, số, gạch dưới (_) hoặc gạch ngang (-) (ai_id_khong_hop_le)",
    ai_url_khong_hop_le: "Base URL không hợp lệ (ai_url_khong_hop_le)",
    ai_dich_bi_chan: "Địa chỉ đích bị chặn theo chính sách bảo mật (ai_dich_bi_chan)",
    ai_qua_nhieu_nguon: "Đã đạt giới hạn số lượng nguồn AI cho phép (ai_qua_nhieu_nguon)",
    ai_khoa_qua_dai: "Khoá API quá dài (ai_khoa_qua_dai)",
    doi_url_can_nhap_lai_khoa: "Khi đổi Base URL, cần nhập lại khoá API (doi_url_can_nhap_lai_khoa)",
    ha_agent_khong_an_toan: "Không dùng agent conversation.home_assistant vì lý do an toàn (ha_agent_khong_an_toan)",
    khong_duoc_xoa_preset: "Không được xoá nguồn AI mặc định (preset) (khong_duoc_xoa_preset)",
  };

  function formatAiError(rawErr) {
    const code = String(rawErr || "").trim();
    if (!code) return "Lỗi không rõ";
    if (hasOwn(AI_ERROR_MESSAGES, code)) return AI_ERROR_MESSAGES[code];
    return code;
  }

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

  function isPresetId(id) {
    for (let i = 0; i < PLATFORM_DEFS.length; i++) {
      if (PLATFORM_DEFS[i].id === id) return true;
    }
    return false;
  }

  function makeCustomSourceDef(src) {
    const label = (src && (src.name || src.label || src.id)) ? String(src.name || src.label || src.id) : "Nguồn tuỳ biến";
    if (isHaSource(src)) {
      return {
        id: src && src.id ? String(src.id) : "",
        type: "home_assistant",
        name: label,
        cardTitle: label,
        shortDesc: "Home Assistant AI (tuỳ biến)",
        urlPlaceholder: "http://homeassistant.local:8123",
        keyPlaceholder: "Long-Lived Access Token",
        agentPlaceholder: "vd: conversation.openai_conversation",
        defaultBaseUrl: "",
        defaultIsLan: true,
        isCustom: true,
      };
    }
    return {
      id: src && src.id ? String(src.id) : "",
      type: "openai_compat",
      name: label,
      cardTitle: label,
      shortDesc: "OpenAI tương thích (tuỳ biến)",
      urlPlaceholder: "http://c2a:8080/v1",
      keyPlaceholder: "Khoá API (tuỳ chọn nếu máy chủ không yêu cầu)",
      modelPlaceholder: "glm-5.3",
      defaultBaseUrl: "",
      defaultIsLan: false,
      isCustom: true,
    };
  }

  function resolveSourceKind(src) {
    if (!src) return "openai_compat";
    const prov = String(src.provider || "").trim().toLowerCase();
    if (prov === "gemini") return "gemini";
    if (prov === "openai") return "openai";
    if (prov === "ollama") return "ollama";
    if (prov === "home_assistant" || prov === "ha") return "home_assistant";

    const t = normalizeSourceType(src.type, "");
    const sid = String(src.id || "").trim().toLowerCase();
    if (t === "home_assistant" || sid === "home_assistant") return "home_assistant";
    if (sid === "gemini") return "gemini";
    if (sid === "openai") return "openai";
    if (sid === "ollama") return "ollama";

    const url = String(src.base_url || "").trim().toLowerCase();
    if (url.indexOf("generativelanguage.googleapis.com") >= 0) return "gemini";
    if (url.indexOf("api.openai.com") >= 0) return "openai";
    if (url.indexOf(":11434") >= 0 || url.indexOf("ollama") >= 0) return "ollama";

    return "openai_compat";
  }

  function getSourceTypeLabel(src) {
    const kind = resolveSourceKind(src);
    if (kind === "gemini") return "Google Gemini";
    if (kind === "openai") return "OpenAI GPT";
    if (kind === "ollama") return "Ollama Local";
    if (kind === "home_assistant") return "Home Assistant AI";
    return "OpenAI tương thích";
  }

  function normalizeSourcesResponse(data) {
    const rawList = Array.isArray(data)
      ? data
      : (data && Array.isArray(data.sources) ? data.sources : (data && Array.isArray(data.items) ? data.items : []));
    const addonSupervisor = Boolean(data && !Array.isArray(data) && data.addon_supervisor === true);
    let defaultId = "";
    if (data && !Array.isArray(data)) {
      defaultId = String(data.default_source_id || data.default_id || data.default_source || data.default || "");
    }
    const defById = Object.create(null);
    for (let i = 0; i < PLATFORM_DEFS.length; i++) defById[PLATFORM_DEFS[i].id] = PLATFORM_DEFS[i];

    const merged = [];
    const seen = Object.create(null);
    for (let i = 0; i < rawList.length; i++) {
      const item = rawList[i];
      if (!item || !item.id) continue;
      const id = String(item.id);
      if (seen[id]) continue;
      seen[id] = true;

      const isPreset = isPresetId(id) || item.is_preset === true;
      const hasKey = Boolean(item.has_key);
      const rawBaseUrl = typeof item.base_url === "string" ? item.base_url : "";
      const usesSupervisor = Boolean(item.uses_supervisor);

      if (isPreset && !hasKey && !String(rawBaseUrl || "").trim() && !usesSupervisor) {
        continue;
      }

      const def = defById[id] || null;
      const type = normalizeSourceType(item.type, def ? def.type : "openai_compat");
      const baseUrl = rawBaseUrl || (def ? def.defaultBaseUrl : "");
      const isHa = type === "home_assistant" || id === "home_assistant";
      let isLan = false;
      if (typeof item.is_lan === "boolean") {
        isLan = item.is_lan;
      } else if (isHa) {
        isLan = true;
      } else if (baseUrl) {
        isLan = isLocalOrLanUrl(baseUrl);
      } else if (def) {
        isLan = Boolean(def.defaultIsLan);
      }
      const name = (item.name && String(item.name).trim())
        || (item.label && String(item.label).trim())
        || (def ? def.name : id);

      const src = Object.assign({}, item, {
        id: id,
        is_preset: isPreset,
        _fromServer: true,
        type: type,
        provider: item.provider ? String(item.provider) : (def ? def.id : ""),
        name: String(name),
        base_url: baseUrl,
        model: typeof item.model === "string" ? item.model : "",
        agent_id: typeof item.agent_id === "string" ? item.agent_id : "",
        has_key: hasKey,
        key_hint: item.key_hint ? String(item.key_hint) : "",
        state: item.state ? String(item.state) : "",
        is_lan: isLan,
        uses_supervisor: usesSupervisor,
      });
      if (!defaultId && (item.is_default || item.default)) defaultId = src.id;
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
    if (src.is_preset === false && src._fromServer && Boolean(src.base_url)) return true;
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
            errEl.textContent = String(window.RaloErrors.text(res.error));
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

    const reset = () => {
      inp.value = "";
      inp.type = "password";
      eyeBtn.setAttribute("aria-pressed", "false");
      putNodes(ctx, eyeBtn, makeIcon(ctx, "eye"));
    };

    const row = h("div", { class: "field-row ai-key-row" }, inp, eyeBtn);
    return { input: inp, eyeBtn: eyeBtn, row: row, reset: reset };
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
    let expandedId = "";

    const byId = Object.create(null);
    const defById = Object.create(null);
    for (let i = 0; i < PLATFORM_DEFS.length; i++) defById[PLATFORM_DEFS[i].id] = PLATFORM_DEFS[i];
    for (let i = 0; i < sources.length; i++) byId[sources[i].id] = sources[i];

    const cardCtrls = Object.create(null);
    const loadedModelsById = Object.create(null);
    const lastTestErrorById = Object.create(null);

    function getDef(id) {
      if (defById[id]) return defById[id];
      if (byId[id]) return makeCustomSourceDef(byId[id]);
      return null;
    }

    function sourceNeedsKey(src) {
      if (!src) return false;
      if (isHaSource(src)) return !(addonSupervisor || src.uses_supervisor);
      const kind = resolveSourceKind(src);
      if (kind === "ollama") return false;
      if (kind === "gemini" || kind === "openai") return true;
      if (src.state === "ok" || src.state === "active" || src.state === "ready") return false;
      return !src.is_lan;
    }

    function getDotStatus(src) {
      const st = String((src && src.state) || "").trim().toLowerCase();
      if (st === "disabled" || st === "error" || st === "loi" || (src && lastTestErrorById[src.id] === true)) {
        return { cls: "ai-dot err", label: "Lỗi" };
      }
      if (st === "paused") {
        return { cls: "ai-dot paused", label: "Đang tạm dừng" };
      }
      if (src && !src.has_key && sourceNeedsKey(src)) {
        return { cls: "ai-dot paused", label: "Chưa có khoá" };
      }
      return { cls: "ai-dot ok", label: "Sẵn sàng" };
    }

    const defaultSelect = h("select", {
      id: "ai-default-select",
      "aria-label": "Nguồn AI mặc định",
    });
    const defaultMissingWarn = h("div", {
      id: "ai-default-missing-warn",
      class: "notice bad ai-default-missing-warn",
      role: "alert",
      hidden: true,
    });
    const testBtn = h("button", { id: "ai-test-btn", type: "button", class: "btn primary" }, makeIcon(ctx, "bolt"), " Kiểm tra kết nối AI");
    const testResultEl = h("div", { id: "ai-test-result", class: "ai-test-result", hidden: true });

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
      const def = getDef(targetId);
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

    function syncDefaultSelectUi() {
      const opts = [];
      if (sources.length === 0) {
        opts.push(h("option", { value: "", selected: !defaultId }, "-- Chưa có nguồn AI nào --"));
      } else if (!defaultId) {
        opts.push(h("option", { value: "", selected: true }, "-- Chọn nguồn AI mặc định --"));
      }
      for (let i = 0; i < sources.length; i++) {
        const src = sources[i];
        opts.push(h("option", { value: src.id, selected: src.id === defaultId }, src.name || src.id));
      }
      const isMissingDefault = Boolean(defaultId && !byId[defaultId]);
      if (isMissingDefault) {
        opts.push(h("option", { value: defaultId, selected: true }, defaultId + " (đã bị xoá / không tồn tại)"));
        defaultMissingWarn.hidden = false;
        defaultMissingWarn.textContent = "Nguồn AI mặc định \"" + defaultId + "\" đã bị xoá hoặc không tồn tại. Vui lòng chọn nguồn khác làm mặc định.";
      } else {
        defaultMissingWarn.hidden = true;
        defaultMissingWarn.textContent = "";
      }
      putNodes(ctx, defaultSelect, opts);
      defaultSelect.value = defaultId || "";
    }

    function syncExpandedRowsUi() {
      for (let i = 0; i < sources.length; i++) {
        const src = sources[i];
        if (!src || !src.id) continue;
        const ctrl = cardCtrls[src.id];
        if (!ctrl) continue;
        const isOpen = src.id === expandedId;
        if (ctrl.detailEl) ctrl.detailEl.hidden = !isOpen;
        if (ctrl.rowBtn) ctrl.rowBtn.setAttribute("aria-expanded", isOpen ? "true" : "false");
        if (ctrl.cardEl) {
          if (ctrl.cardEl.classList && ctrl.cardEl.classList.toggle) {
            ctrl.cardEl.classList.toggle("is-expanded", isOpen);
          } else {
            ctrl.cardEl.className = "ai-src-row-card" + (isOpen ? " is-expanded" : "") + (src.id === defaultId ? " is-default" : "");
          }
        }
      }
    }

    function updateRowStatusDot(targetId) {
      const src = byId[targetId];
      const ctrl = cardCtrls[targetId];
      if (!src || !ctrl || !ctrl.dotEl) return;
      const dotInfo = getDotStatus(src);
      ctrl.dotEl.className = dotInfo.cls;
      ctrl.dotEl.setAttribute("title", dotInfo.label);
      ctrl.dotEl.setAttribute("aria-label", dotInfo.label);
    }

    function updateDefaultAndRowStatesUi() {
      syncDefaultSelectUi();
      for (let i = 0; i < sources.length; i++) {
        const id = sources[i].id;
        const src = byId[id];
        const ctrl = cardCtrls[id];
        const isDef = id === defaultId;
        if (ctrl && src) {
          if (ctrl.defaultBadgeEl) ctrl.defaultBadgeEl.hidden = !isDef;
          if (ctrl.setDefaultBtn) ctrl.setDefaultBtn.disabled = isDef;
          if (ctrl.cardEl) {
            if (ctrl.cardEl.classList && ctrl.cardEl.classList.toggle) {
              ctrl.cardEl.classList.toggle("is-default", isDef);
            } else {
              ctrl.cardEl.className = "ai-src-row-card" + (id === expandedId ? " is-expanded" : "") + (isDef ? " is-default" : "");
            }
          }
          updateRowStatusDot(id);
        }
      }
      syncExpandedRowsUi();
    }

    function buildDraftOrSavedPayload(id) {
      const src = byId[id];
      const def = getDef(id);
      const ctrl = cardCtrls[id];
      if (!src || !def) return { source_id: id };
      const baseUrl = ctrl && ctrl.urlInput ? ctrl.urlInput.value.trim() : (src.base_url || "");
      const apiKey = ctrl && ctrl.keyInput ? ctrl.keyInput.value.trim() : "";
      const model = ctrl && ctrl.modelInput ? ctrl.modelInput.value.trim() : (src.model || "");
      const agentId = ctrl && ctrl.agentInput ? ctrl.agentInput.value.trim() : (src.agent_id || "");
      const name = (ctrl && ctrl.nameInput ? ctrl.nameInput.value.trim() : "") || src.name;

      const isHa = isHaSource(def) || isHaSource(src);
      const sameUrl = baseUrl === (src.base_url || "");
      const sameModel = isHa ? (agentId === (src.agent_id || src.model || "")) : (model === (src.model || ""));
      const sameTokens = !(ctrl && ctrl.tokensInput) || (Number(ctrl.tokensInput.value) || 0) === (Number(src.max_tokens) || 0);
      if (isSourceConfigured(src, addonSupervisor) && sameUrl && !apiKey && sameTokens) {
        if (sameModel) return { source_id: id };
        if (!isHa) {
          return model ? { source_id: id, model } : { source_id: id };
        }
      }
      const payload = {
        source_id: id,
        type: def.type,
        name: name,
        base_url: baseUrl,
      };
      if (isHa) {
        payload.agent_id = agentId;
      } else {
        payload.model = model;
        if (ctrl && ctrl.tokensInput) payload.max_tokens = Math.min(4096, Math.max(0, Math.round(Number(ctrl.tokensInput.value) || 0)));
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

    async function setDefaultSource(targetId, displayName) {
      const res = await runWithOptionalConfirm(
        ctx,
        "/api/ai/default",
        "POST",
        { source_id: targetId },
        "Xác nhận đổi nền tảng AI mặc định",
        (m) => { confirmModeState = m; },
        () => confirmModeState
      );
      if (!res) return false;
      if (res.error) {
        if (ctx.toast) ctx.toast("Không đổi được mặc định: " + formatAiError(res.error), 4500);
        return false;
      }
      defaultId = targetId;
      updateDefaultAndRowStatesUi();
      const label = displayName || (byId[targetId] && byId[targetId].name) || targetId;
      if (ctx.toast) ctx.toast("Đã chọn nền tảng mặc định: " + label);
      return true;
    }

    function renderResultInto(el, baseClass, statusClass, titleText, detailText) {
      if (!el) return;
      el.hidden = false;
      el.className = baseClass + " " + statusClass;
      putNodes(ctx, el, h("strong", {}, titleText), detailText ? h("span", {}, " · " + detailText) : null);
    }

    let topProbeSeq = 0;

    async function runProbeTest(targetId, extraResultEl) {
      const targetCtrl = cardCtrls[targetId];
      const targetSrc = byId[targetId];
      const startUrl = targetCtrl && targetCtrl.urlInput ? targetCtrl.urlInput.value.trim() : ((targetSrc && targetSrc.base_url) || "");
      const payload = buildDraftOrSavedPayload(targetId);
      const isSavedProbe = !hasOwn(payload, "base_url");
      const myTopSeq = ++topProbeSeq;
      const myCardSeq = targetCtrl ? ((targetCtrl.probeSeq || 0) + 1) : 1;
      if (targetCtrl) targetCtrl.probeSeq = myCardSeq;

      testBtn.disabled = true;
      if (targetCtrl && targetCtrl.testBtn) targetCtrl.testBtn.disabled = true;
      testResultEl.hidden = false;
      testResultEl.className = "ai-test-result notice";
      putNodes(ctx, testResultEl, h("span", {}, "Đang kiểm tra kết nối AI…"));
      if (extraResultEl) {
        extraResultEl.hidden = false;
        extraResultEl.className = "ai-test-result ai-src-test-result notice";
        putNodes(ctx, extraResultEl, h("span", {}, "Đang kiểm tra kết nối AI…"));
      }

      const res = await runWithOptionalConfirm(
        ctx,
        "/api/ai/test",
        "POST",
        payload,
        "Xác nhận kiểm tra nguồn AI nháp",
        (m) => { confirmModeState = m; },
        () => confirmModeState
      );
      const isLatestTop = myTopSeq === topProbeSeq;
      const isLatestCard = !targetCtrl || targetCtrl.probeSeq === myCardSeq;
      if (isLatestTop) testBtn.disabled = false;
      if (isLatestCard && targetCtrl && targetCtrl.testBtn) targetCtrl.testBtn.disabled = false;
      if (!res) {
        if (isLatestTop) testResultEl.hidden = true;
        if (extraResultEl && isLatestCard) extraResultEl.hidden = true;
        return;
      }

      if (res.ok) {
        lastTestErrorById[targetId] = false;
        updateRowStatusDot(targetId);
        if (!isSavedProbe || res.resolved_base_url_persisted !== false) {
          applyResolvedBaseUrl(targetId, startUrl, res.resolved_base_url, isSavedProbe);
        }
        const parts = [];
        if (res.latency_ms != null) parts.push(res.latency_ms + " ms");
        if (Array.isArray(res.models)) parts.push(res.models.length + " model");
        if (res.http_status) parts.push("HTTP " + res.http_status);
        const detail = parts.join(" · ");
        if (isLatestTop) renderResultInto(testResultEl, "ai-test-result", "notice ok", "Kết nối thành công", detail);
        if (extraResultEl && isLatestCard) renderResultInto(extraResultEl, "ai-test-result ai-src-test-result", "notice ok", "Kết nối thành công", detail);
        if (Array.isArray(res.models) && res.models.length) {
          loadedModelsById[targetId] = res.models;
          if (targetCtrl && targetCtrl.modelSelect) {
            populateModelSelect(targetCtrl.modelSelect, res.models, targetCtrl.modelInput ? targetCtrl.modelInput.value.trim() : "");
          }
        }
      } else {
        lastTestErrorById[targetId] = true;
        updateRowStatusDot(targetId);
        const errBits = [];
        // Câu dễ hiểu cho hai lỗi hay gặp; vẫn giữ mã lỗi để tra cứu.
        const giaiThich = { chua_chon_model: "Chọn một model chat trong danh sách rồi thử lại",
          phan_hoi_rong: "Model trả về không có chữ — có thể không phải model chat",
          phan_hoi_bi_cat: "Câu trả lời bị cắt vì hết giới hạn token — để trống «Giới hạn token» (không giới hạn) hoặc tăng lên rồi Lưu" };
        if (res.error_code && giaiThich[res.error_code]) errBits.push(giaiThich[res.error_code]);
        if (res.step) errBits.push("Bước: " + res.step);
        if (res.error_code) errBits.push("Mã lỗi: " + res.error_code);
        else if (res.error) errBits.push(String(res.error));
        if (res.http_status) errBits.push("HTTP " + res.http_status);
        if (res.latency_ms != null) errBits.push(res.latency_ms + " ms");
        const detail = errBits.join(" · ");
        if (Array.isArray(res.models) && res.models.length) {
          loadedModelsById[targetId] = res.models;
          if (targetCtrl && targetCtrl.modelSelect) {
            populateModelSelect(targetCtrl.modelSelect, res.models, targetCtrl.modelInput ? targetCtrl.modelInput.value.trim() : "");
          }
        }
        if (isLatestTop) renderResultInto(testResultEl, "ai-test-result", "notice bad", "Kiểm tra thất bại", detail);
        if (extraResultEl && isLatestCard) renderResultInto(extraResultEl, "ai-test-result ai-src-test-result", "notice bad", "Kiểm tra thất bại", detail);
      }
    }

    defaultSelect.addEventListener("change", async () => {
      const nextId = String(defaultSelect.value || "").trim();
      if (!nextId || nextId === defaultId || !byId[nextId]) {
        defaultSelect.value = defaultId || "";
        return;
      }
      defaultSelect.disabled = true;
      let ok = false;
      try {
        ok = await setDefaultSource(nextId, byId[nextId].name);
      } finally {
        defaultSelect.disabled = false;
      }
      if (!ok) {
        defaultSelect.value = defaultId || "";
      }
    });

    testBtn.addEventListener("click", () => {
      let targetId = "";
      if (defaultId && byId[defaultId]) targetId = defaultId;
      else if (expandedId && byId[expandedId]) targetId = expandedId;
      else if (sources.length > 0) targetId = sources[0].id;
      if (!targetId) {
        if (ctx.toast) ctx.toast("Chưa có nguồn AI nào để kiểm tra.", 3500);
        return;
      }
      runProbeTest(targetId, null);
    });

    const sourceCardsWrap = h("div", { class: "ai-src-list" });
    let autoReplyLoaded = false;

    const block1 = makeSection(ctx, "ai-default-card", "Nguồn AI mặc định",
      h("div", { class: "ai-default-head" },
        h("p", { class: "inote" }, "Đồng bộ với Trợ lý AI trong chat để tóm tắt, dịch thuật và gợi ý trả lời."),
        testBtn),
      h("div", { class: "field ai-default-row" },
        h("label", { for: "ai-default-select" }, "Nguồn mặc định"),
        defaultSelect),
      defaultMissingWarn,
      testResultEl);

    function buildSourceRowCard(src) {
      const def = getDef(src.id) || makeCustomSourceDef(src);
      const ctrl = {};
      cardCtrls[src.id] = ctrl;
      const isPreset = src.is_preset === true;
      const isHa = isHaSource(src);
      const usesSup = isHa && (Boolean(src.uses_supervisor) || addonSupervisor);
      const kind = resolveSourceKind(src);
      const isExpanded = expandedId === src.id;

      const dotInfo = getDotStatus(src);
      const dotEl = h("span", {
        class: dotInfo.cls,
        title: dotInfo.label,
        "aria-label": dotInfo.label,
      });
      ctrl.dotEl = dotEl;

      const scopeText = src.is_lan ? "Trong LAN" : "Ngoài Internet";
      const modelSummaryText = isHa ? (src.agent_id || src.model || "—") : (src.model || "—");
      const defaultBadgeEl = h("span", { class: "pill ok ai-default-pill", hidden: src.id !== defaultId }, "Mặc định");
      ctrl.defaultBadgeEl = defaultBadgeEl;

      const rowBtn = h("button", {
        type: "button",
        class: "ai-src-row",
        "aria-expanded": isExpanded ? "true" : "false",
        onclick: () => {
          expandedId = expandedId === src.id ? "" : src.id;
          syncExpandedRowsUi();
        },
      },
      dotEl,
      h("span", { class: "ai-src-row-name" }, src.name || src.id),
      h("span", { class: "ai-src-row-type" }, getSourceTypeLabel(src)),
      h("span", { class: "ai-src-row-model" }, modelSummaryText),
      h("span", { class: "pill ai-scope-pill" + (src.is_lan ? " ok" : "") }, scopeText),
      defaultBadgeEl);
      ctrl.rowBtn = rowBtn;

      const detailKids = [];
      if (kind === "gemini") {
        detailKids.push(h("div", { class: "ai-src-link-row" },
          h("a", { href: "https://aistudio.google.com/apikey", target: "_blank", rel: "noopener noreferrer", class: "ai-ext-link" }, "Lấy key Gemini tại Google AI Studio ↗")));
      } else if (kind === "openai") {
        detailKids.push(h("div", { class: "ai-src-link-row" },
          h("a", { href: "https://platform.openai.com/api-keys", target: "_blank", rel: "noopener noreferrer", class: "ai-ext-link" }, "Lấy key tại OpenAI Platform ↗")));
      }
      if (isHa) {
        detailKids.push(h("p", { class: "inote" }, "Mặc định chỉ dùng cho gợi ý thủ công (P1)."));
      }

      const nameIn = h("input", {
        id: "ai-src-name-" + src.id,
        type: "text",
        value: src.name || "",
        placeholder: "Tên nguồn AI",
      });
      ctrl.nameInput = nameIn;
      detailKids.push(h("div", { class: "field" }, h("label", { for: "ai-src-name-" + src.id }, "Tên nguồn"), nameIn));

      const hideUrlKey = isHa && usesSup;
      let urlIn = null;
      let keyField = null;
      if (hideUrlKey) {
        detailKids.push(h("div", { class: "notice" }, "Add-on dùng token Supervisor, không cần nhập khoá"));
      } else {
        urlIn = h("input", {
          id: "ai-src-url-" + src.id,
          type: "url",
          value: src.base_url || "",
          placeholder: def.urlPlaceholder || def.defaultBaseUrl || "http://c2a:8080/v1",
        });
        ctrl.urlInput = urlIn;

        if (kind === "gemini" || kind === "openai") {
          detailKids.push(h("details", { class: "ai-adv" },
            h("summary", {}, "Nâng cao: Base URL"),
            h("div", { class: "field" }, h("label", { for: "ai-src-url-" + src.id }, "Base URL"), urlIn)));
        } else {
          let urlLbl = "Base URL";
          if (isHa) urlLbl = "URL Home Assistant";
          else if (kind === "ollama") urlLbl = "Endpoint";
          detailKids.push(h("div", { class: "field" },
            h("label", { for: "ai-src-url-" + src.id }, urlLbl),
            urlIn));
        }

        keyField = createPasswordField(ctx, {
          id: "ai-src-key-" + src.id,
          label: isHa ? "Long-Lived Access Token" : "API Key",
          placeholder: keyPlaceholderFor(src, def),
        });
        ctrl.keyInput = keyField.input;
        detailKids.push(h("div", { class: "field" },
          h("label", { for: "ai-src-key-" + src.id }, isHa ? "Long-Lived Access Token" : "API Key"),
          keyField.row));
      }

      let modelIn = null;
      let modelSelect = null;
      let agentIn = null;
      if (isHa) {
        agentIn = h("input", {
          id: "ai-src-agent-" + src.id,
          type: "text",
          value: src.agent_id || src.model || "",
          placeholder: def.agentPlaceholder || "vd: conversation.openai_conversation",
        });
        ctrl.agentInput = agentIn;
        detailKids.push(h("div", { class: "field" },
          h("label", { for: "ai-src-agent-" + src.id }, "Agent ID"),
          agentIn,
          h("p", { class: "inote" }, "Không dùng conversation.home_assistant (Agent mặc định có thể chạy lệnh thiết bị).")));
      } else {
        const curModel = src.model || "";
        modelSelect = h("select", {
          id: "ai-src-model-select-" + src.id,
          "aria-label": "Danh sách model AI",
        });
        populateModelSelect(modelSelect, loadedModelsById[src.id] || [], curModel);
        ctrl.modelSelect = modelSelect;

        modelIn = h("input", {
          id: "ai-src-model-" + src.id,
          type: "text",
          value: curModel,
          placeholder: def.modelPlaceholder || "Nhập tên model…",
        });
        ctrl.modelInput = modelIn;

        modelSelect.addEventListener("change", () => {
          if (modelSelect.value) {
            modelIn.value = modelSelect.value;
          }
        });
        modelIn.addEventListener("input", () => {
          modelSelect.value = modelIn.value;
        });

        const loadModelsBtn = h("button", { type: "button", class: "btn sm ai-load-models-btn" }, "Tải model");
        loadModelsBtn.addEventListener("click", async () => {
          const startUrl = ctrl.urlInput ? ctrl.urlInput.value.trim() : (src.base_url || "");
          const payload = buildDraftOrSavedPayload(src.id);
          const isSavedProbe = !hasOwn(payload, "base_url");

          loadModelsBtn.disabled = true;
          const res = await runWithOptionalConfirm(
            ctx,
            "/api/ai/models",
            "POST",
            payload,
            "Xác nhận tải danh sách model",
            (m) => { confirmModeState = m; },
            () => confirmModeState
          );
          loadModelsBtn.disabled = false;
          if (!res) return;
          if (res.error) {
            if (ctx.toast) ctx.toast("Không tải được model: " + window.RaloErrors.text(res.error), 4500);
            return;
          }
          if (!isSavedProbe || res.resolved_base_url_persisted !== false) {
            applyResolvedBaseUrl(src.id, startUrl, res.resolved_base_url, isSavedProbe);
          }
          const models = Array.isArray(res.models) ? res.models : [];
          loadedModelsById[src.id] = models;
          populateModelSelect(modelSelect, models, modelIn.value.trim());
          if (ctx.toast) ctx.toast("Đã tải " + models.length + " model");
        });

        detailKids.push(h("div", { class: "field ai-model-field" },
          h("label", { for: "ai-src-model-" + src.id }, "Model mặc định"),
          h("div", { class: "field-row ai-model-row" }, modelSelect, loadModelsBtn),
          modelIn));
        // Như «Maximum tokens» của LLM trên HA: người dùng tự đặt. Model suy nghĩ dài (VAI-1.3…) cần 2000+.
        const tokIn = h("input", { id: "ai-src-tokens-" + src.id, type: "number", min: "0", max: "4096", step: "1",
          value: src.max_tokens ? String(src.max_tokens) : "", placeholder: "Không giới hạn", inputmode: "numeric" });
        ctrl.tokensInput = tokIn;
        detailKids.push(h("div", { class: "field ai-tokens-field" },
          h("label", { for: "ai-src-tokens-" + src.id }, "Giới hạn token (tuỳ chọn)"),
          tokIn,
          h("p", { class: "inote" }, "Để trống = không giới hạn, model tự quyết như LLM trên HA. Câu bị cắt vì giới hạn sẽ báo lỗi, không gửi.")));
      }

      const cardTestResultEl = h("div", { class: "ai-test-result ai-src-test-result", hidden: true });
      ctrl.testResultEl = cardTestResultEl;

      const saveBtn = h("button", { type: "button", class: "btn primary sm ai-save-btn" }, "Lưu");
      saveBtn.addEventListener("click", async () => {
        const nextName = nameIn.value.trim() || (isPreset ? (src.name || def.name) : "");
        if (!nextName) {
          if (ctx.toast) ctx.toast("Vui lòng nhập tên nguồn AI.", 4000);
          return;
        }
        const body = {
          type: isHa ? "home_assistant" : (src.type || "openai_compat"),
          name: nextName,
        };
        if (src.provider) body.provider = src.provider;

        if (isHa) {
          const agentVal = agentIn ? agentIn.value.trim() : "";
          if (!agentVal) {
            if (ctx.toast) ctx.toast("Vui lòng nhập agent_id cho Home Assistant.", 4000);
            return;
          }
          if (agentVal === "conversation.home_assistant") {
            if (ctx.toast) ctx.toast("Không dùng conversation.home_assistant vì lý do an toàn.", 5000);
            return;
          }
          body.agent_id = agentVal;
          if (!usesSup) {
            const urlVal = urlIn ? urlIn.value.trim() : "";
            if (urlVal) body.base_url = urlVal;
            const keyVal = keyField && keyField.input ? keyField.input.value.trim() : "";
            if (keyVal) body.api_key = keyVal;
          }
        } else {
          let urlVal = urlIn ? urlIn.value.trim() : (def.defaultBaseUrl || "");
          if (kind === "ollama" && !urlVal) urlVal = "http://127.0.0.1:11434/v1";
          if (!urlVal) {
            if (ctx.toast) ctx.toast("Vui lòng nhập Base URL.", 4000);
            return;
          }
          body.base_url = urlVal;
          body.model = modelIn ? modelIn.value.trim() : "";
          if (ctrl.tokensInput) body.max_tokens = Math.min(4096, Math.max(0, Math.round(Number(ctrl.tokensInput.value) || 0)));
          const keyVal = keyField && keyField.input ? keyField.input.value.trim() : "";
          if (keyVal) body.api_key = keyVal;
        }

        saveBtn.disabled = true;
        let res;
        try {
          res = await runWithRequiredConfirm(ctx, "/api/ai/sources/" + encodeURIComponent(src.id), "PUT", body, "Xác nhận lưu " + nextName);
        } finally {
          saveBtn.disabled = false;
        }
        if (!res) return;
        if (res.error) {
          if (ctx.toast) ctx.toast("Lưu lỗi: " + formatAiError(res.error), 5000);
          return;
        }
        const updated = (res && res.source && typeof res.source === "object" && res.source.id) ? res.source : res;
        let nextUrl = src.base_url;
        if (typeof updated.base_url === "string") {
          nextUrl = updated.base_url;
        } else if (hasOwn(body, "base_url")) {
          nextUrl = body.base_url;
        }
        let nextModel = "";
        if (!isHa) {
          nextModel = typeof updated.model === "string" ? updated.model : (body.model || "");
        }
        let nextAgent = "";
        if (isHa) {
          nextAgent = typeof updated.agent_id === "string" ? updated.agent_id : body.agent_id;
        }
        const nextIsLan = typeof updated.is_lan === "boolean"
          ? updated.is_lan
          : (isHa || isLocalOrLanUrl(nextUrl));
        const resolvedName = (updated.name && String(updated.name).trim())
          || (updated.label && String(updated.label).trim())
          || nextName;
        Object.assign(src, updated, {
          id: src.id,
          is_preset: isPreset,
          _fromServer: true,
          type: normalizeSourceType(updated.type, isHa ? "home_assistant" : "openai_compat"),
          provider: updated.provider ? String(updated.provider) : (src.provider || ""),
          name: String(resolvedName),
          base_url: nextUrl,
          model: nextModel,
          agent_id: nextAgent,
          is_lan: nextIsLan,
        });
        if (keyField && keyField.input) {
          keyField.reset();
          keyField.input.placeholder = keyPlaceholderFor(src, def);
        }
        lastTestErrorById[src.id] = false;
        expandedId = "";
        autoReplyLoaded = false;
        rebuildSourcesUi();
        if (ctx.toast) ctx.toast("Đã lưu cấu hình " + src.name);
        if (typeof ctx.renderSettings === "function") ctx.renderSettings("set-ai");
      });

      const cardTestBtn = h("button", {
        type: "button",
        class: "btn sm ai-src-test-btn",
        onclick: () => runProbeTest(src.id, cardTestResultEl),
      }, "Kiểm tra kết nối");
      ctrl.testBtn = cardTestBtn;

      const setDefBtn = h("button", {
        type: "button",
        class: "btn sm ai-set-default-btn",
        disabled: src.id === defaultId,
        onclick: async () => {
          setDefBtn.disabled = true;
          try {
            await setDefaultSource(src.id, src.name);
          } finally {
            setDefBtn.disabled = src.id === defaultId;
          }
        },
      }, "Đặt mặc định");
      ctrl.setDefaultBtn = setDefBtn;

      const actionKids = [saveBtn, cardTestBtn, setDefBtn];

      if (src.has_key && !hideUrlKey) {
        const clearBtn = h("button", { type: "button", class: "btn sm danger ai-clear-key-btn" }, "Xoá khoá");
        clearBtn.addEventListener("click", async () => {
          clearBtn.disabled = true;
          let res;
          try {
            const clearBody = { type: src.type || "openai_compat", name: src.name, clear_key: true };
            if (src.provider) clearBody.provider = src.provider;
            res = await runWithRequiredConfirm(
              ctx,
              "/api/ai/sources/" + encodeURIComponent(src.id),
              "PUT",
              clearBody,
              "Xác nhận xoá khoá " + src.name
            );
          } finally {
            clearBtn.disabled = false;
          }
          if (!res) return;
          if (res.error) {
            if (ctx.toast) ctx.toast("Xoá khoá lỗi: " + formatAiError(res.error), 5000);
            return;
          }
          src.has_key = false;
          src.key_hint = "";
          if (keyField && keyField.input) {
            keyField.reset();
            keyField.input.placeholder = keyPlaceholderFor(src, def);
          }
          autoReplyLoaded = false;
          rebuildSourcesUi();
          if (ctx.toast) ctx.toast("Đã xoá khoá " + src.name);
          if (typeof ctx.renderSettings === "function") ctx.renderSettings("set-ai");
        });
        actionKids.push(clearBtn);
      }

      if (src.is_preset === false) {
        const delBtn = h("button", {
          type: "button",
          class: "btn sm danger ai-delete-src-btn",
          onclick: async () => {
            delBtn.disabled = true;
            try {
              if (typeof ctx.uiConfirm === "function") {
                const ok = await ctx.uiConfirm("Xoá nguồn AI \"" + src.name + "\"?");
                if (!ok) return;
              }
              const res = await runWithRequiredConfirm(
                ctx,
                "/api/ai/sources/" + encodeURIComponent(src.id),
                "DELETE",
                {},
                "Xác nhận xoá nguồn AI " + src.name
              );
              if (!res) return;
              if (res.error) {
                if (ctx.toast) ctx.toast("Xoá nguồn lỗi: " + formatAiError(res.error), 5000);
                return;
              }
              const idx = sources.findIndex((item) => item && item.id === src.id);
              if (idx >= 0) sources.splice(idx, 1);
              delete byId[src.id];
              delete loadedModelsById[src.id];
              delete lastTestErrorById[src.id];
              delete cardCtrls[src.id];
              if (expandedId === src.id) expandedId = "";
              if (hasOwn(res, "default_source_id")) {
                defaultId = String(res.default_source_id || "");
              } else if (hasOwn(res, "default")) {
                defaultId = String(res.default || "");
              } else if (defaultId === src.id) {
                defaultId = sources.length > 0 ? sources[0].id : "";
              }
              autoReplyLoaded = false;
              rebuildSourcesUi();
              if (ctx.toast) ctx.toast("Đã xoá nguồn AI " + src.name);
              if (typeof ctx.renderSettings === "function") ctx.renderSettings("set-ai");
            } finally {
              delBtn.disabled = false;
            }
          },
        }, "Xoá");
        actionKids.push(delBtn);
      }

      const detailEl = h("div", { class: "ai-src-detail", hidden: !isExpanded },
        detailKids,
        cardTestResultEl,
        h("div", { class: "field-row ai-src-actions" }, actionKids));
      ctrl.detailEl = detailEl;

      const cardEl = h("div", {
        id: "ai-src-" + src.id,
        class: "ai-src-row-card" + (isExpanded ? " is-expanded" : "") + (src.id === defaultId ? " is-default" : ""),
        "data-source-id": src.id,
        "data-custom-source": isPreset ? "false" : "true",
      }, rowBtn, detailEl);
      ctrl.cardEl = cardEl;
      return cardEl;
    }

    function rebuildSourcesUi() {
      const ctrlKeys = Object.keys(cardCtrls);
      for (let i = 0; i < ctrlKeys.length; i++) delete cardCtrls[ctrlKeys[i]];

      const rowEls = [];
      for (let i = 0; i < sources.length; i++) {
        const src = sources[i];
        if (!src || !src.id) continue;
        rowEls.push(buildSourceRowCard(src));
      }
      if (rowEls.length === 0) {
        rowEls.push(h("div", { class: "notice ai-src-empty" }, "Chưa có nguồn AI nào được cấu hình. Bấm \"+ Thêm nguồn AI\" để thêm mới."));
      }
      putNodes(ctx, sourceCardsWrap, rowEls);
      updateDefaultAndRowStatesUi();
    }

    function findAddTemplate(tplId) {
      for (let i = 0; i < ADD_PRESET_TEMPLATES.length; i++) {
        if (ADD_PRESET_TEMPLATES[i].id === tplId) return ADD_PRESET_TEMPLATES[i];
      }
      return ADD_PRESET_TEMPLATES[0];
    }

    function suggestNameForTemplate(tpl) {
      const base = (tpl && tpl.defaultName) ? tpl.defaultName : "Nguồn AI";
      const used = Object.create(null);
      for (let i = 0; i < sources.length; i++) {
        const n = String((sources[i] && sources[i].name) || "").trim().toLowerCase();
        if (n) used[n] = true;
      }
      if (!used[base.toLowerCase()]) return base;
      let idx = 2;
      while (used[(base + " " + idx).toLowerCase()]) {
        idx += 1;
      }
      return base + " " + idx;
    }

    const newPresetOpts = [];
    for (let i = 0; i < ADD_PRESET_TEMPLATES.length; i++) {
      const tpl = ADD_PRESET_TEMPLATES[i];
      newPresetOpts.push(h("option", { value: tpl.id, selected: tpl.id === "openai_compat" }, tpl.label));
    }
    const newPresetSel = h("select", { id: "ai-new-preset", "aria-label": "Loại / Mẫu nguồn" }, newPresetOpts);
    newPresetSel.value = "openai_compat";

    const newNameIn = h("input", {
      id: "ai-new-name",
      type: "text",
      placeholder: "vd: Google Gemini, GLM-5.3 Proxy…",
    });
    const newIdIn = h("input", {
      id: "ai-new-id",
      type: "text",
      placeholder: "Để trống để tự tạo từ tên",
    });
    const newUrlIn = h("input", {
      id: "ai-new-url",
      type: "url",
      placeholder: "http://c2a:8080/v1",
    });
    const newScopePill = h("span", {
      id: "ai-new-scope-pill",
      class: "pill ai-scope-pill",
    }, "Ngoài Internet");
    const syncNewScopePill = () => {
      const isLan = isLocalOrLanUrl(newUrlIn.value);
      newScopePill.textContent = isLan ? "Trong LAN" : "Ngoài Internet";
      newScopePill.className = "pill ai-scope-pill" + (isLan ? " ok" : "");
    };
    newUrlIn.addEventListener("input", syncNewScopePill);

    const newKeyField = createPasswordField(ctx, {
      id: "ai-new-key",
      label: "Khoá API",
      placeholder: "Khoá API (tuỳ chọn nếu máy chủ không yêu cầu)",
    });
    const newModelIn = h("input", {
      id: "ai-new-model",
      type: "text",
      placeholder: "vd: glm-5.3",
    });
    const newAgentIn = h("input", {
      id: "ai-new-agent",
      type: "text",
      placeholder: "vd: conversation.openai_conversation",
    });

    const newSupNotice = h("div", { class: "notice", hidden: true }, "Add-on dùng token Supervisor, không cần nhập khoá");
    const newUrlFieldContent = h("div", { class: "field" },
      h("label", { for: "ai-new-url" }, "Base URL"),
      h("div", { class: "field-row" }, newUrlIn, newScopePill));
    const newUrlDirectWrap = h("div", { class: "ai-new-url-direct" });
    const newUrlAdvSummary = h("summary", {}, "Nâng cao: Base URL");
    const newUrlAdv = h("details", { id: "ai-new-url-adv", class: "ai-adv", hidden: true }, newUrlAdvSummary);

    const newKeyFieldWrap = h("div", { class: "field" }, h("label", { for: "ai-new-key" }, "API Key"), newKeyField.row);
    const newModelFieldWrap = h("div", { class: "field" }, h("label", { for: "ai-new-model" }, "Model mặc định"), newModelIn);
    const newAgentFieldWrap = h("div", { class: "field", hidden: true },
      h("label", { for: "ai-new-agent" }, "Agent ID"),
      newAgentIn,
      h("p", { class: "inote" }, "Không dùng conversation.home_assistant (Agent mặc định có thể chạy lệnh thiết bị)."));

    let lastAutoUrl = "";
    let lastAutoName = "";
    function syncAddFormTemplate(suggestName) {
      const tpl = findAddTemplate(newPresetSel.value || "openai_compat");
      const isHaTpl = tpl.type === "home_assistant";
      const hideUrlKey = isHaTpl && addonSupervisor;
      const useAdvUrl = !hideUrlKey && (tpl.id === "gemini" || tpl.id === "openai");

      if (hideUrlKey) {
        newUrlDirectWrap.hidden = true;
        newUrlAdv.hidden = true;
        if (!newUrlFieldContent.parentNode) newUrlDirectWrap.appendChild(newUrlFieldContent);
      } else if (useAdvUrl) {
        newUrlDirectWrap.hidden = true;
        newUrlAdv.hidden = false;
        newUrlAdv.open = false;
        putNodes(ctx, newUrlAdv, newUrlAdvSummary, newUrlFieldContent);
      } else {
        newUrlAdv.hidden = true;
        newUrlDirectWrap.hidden = false;
        putNodes(ctx, newUrlDirectWrap, newUrlFieldContent);
      }

      newKeyFieldWrap.hidden = hideUrlKey;
      newSupNotice.hidden = !hideUrlKey;
      newModelFieldWrap.hidden = isHaTpl;
      newAgentFieldWrap.hidden = !isHaTpl;

      newUrlIn.placeholder = tpl.urlPlaceholder || "http://c2a:8080/v1";
      newKeyField.input.placeholder = tpl.keyPlaceholder || "Khoá API";
      if (tpl.modelPlaceholder) newModelIn.placeholder = tpl.modelPlaceholder;
      if (tpl.agentPlaceholder) newAgentIn.placeholder = tpl.agentPlaceholder;

      const curUrl = newUrlIn.value.trim();
      if (!curUrl || curUrl === lastAutoUrl) {
        newUrlIn.value = tpl.baseUrl || "";
        lastAutoUrl = tpl.baseUrl || "";
      }
      if (suggestName) {
        const curName = newNameIn.value.trim();
        if (!curName || newNameIn.value === lastAutoName) {
          const nextAutoName = suggestNameForTemplate(tpl);
          newNameIn.value = nextAutoName;
          lastAutoName = nextAutoName;
        }
      }
      syncNewScopePill();
    }
    newPresetSel.addEventListener("change", () => syncAddFormTemplate(true));
    syncAddFormTemplate(false);

    const step1CancelBtn = h("button", { type: "button", class: "btn sm ai-add-step1-cancel-btn" }, "Huỷ");
    const step1TypeBtns = [];
    for (let i = 0; i < ADD_PRESET_TEMPLATES.length; i++) {
      const tpl = ADD_PRESET_TEMPLATES[i];
      const btn = h("button", {
        type: "button",
        class: "ai-add-type-btn",
        "data-template-id": tpl.id,
        onclick: () => {
          newPresetSel.value = tpl.id;
          syncAddFormTemplate(true);
          step1El.hidden = true;
          step2El.hidden = false;
          if (typeof newNameIn.focus === "function") newNameIn.focus();
        },
      },
      h("span", { class: "ai-add-type-title" }, tpl.label),
      tpl.shortDesc ? h("span", { class: "ai-add-type-desc" }, tpl.shortDesc) : null);
      step1TypeBtns.push(btn);
    }

    const step1El = h("div", { id: "ai-add-step-1", class: "ai-add-step" },
      h("p", { class: "inote" }, "Bước 1: Chọn loại nguồn AI bạn muốn thêm"),
      h("div", { class: "ai-add-type-grid" }, step1TypeBtns),
      h("div", { class: "field-row ai-src-actions" }, step1CancelBtn));

    const backBtn = h("button", {
      id: "ai-add-back-btn",
      type: "button",
      class: "btn sm",
      onclick: () => {
        newKeyField.reset();
        newModelIn.value = "";
        newAgentIn.value = "";
        step1El.hidden = false;
        step2El.hidden = true;
      },
    }, "← Đổi loại");

    const newSaveBtn = h("button", { id: "ai-new-save-btn", type: "button", class: "btn primary sm" }, "Lưu nguồn mới");
    const newCancelBtn = h("button", { id: "ai-new-cancel-btn", type: "button", class: "btn sm" }, "Huỷ");

    const step2El = h("div", { id: "ai-add-step-2", class: "ai-add-step", hidden: true },
      h("div", { class: "field-row ai-add-step-head" }, backBtn),
      h("div", { class: "field" }, h("label", { for: "ai-new-preset" }, "Loại / Mẫu nguồn"), newPresetSel),
      h("div", { class: "field" }, h("label", { for: "ai-new-name" }, "Tên nguồn"), newNameIn),
      newSupNotice,
      newUrlDirectWrap,
      newUrlAdv,
      newKeyFieldWrap,
      newModelFieldWrap,
      newAgentFieldWrap,
      h("details", { id: "ai-new-id-adv", class: "ai-adv" },
        h("summary", {}, "Nâng cao: Mã nguồn (ID) tuỳ chọn"),
        h("div", { class: "field" }, h("label", { for: "ai-new-id" }, "Mã nguồn (ID, tuỳ chọn)"), newIdIn)),
      h("div", { class: "field-row ai-src-actions" }, newSaveBtn, newCancelBtn));

    const addForm = h("div", { id: "ai-add-source-form", class: "card ai-add-form", hidden: true },
      h("h3", {}, "Thêm nguồn AI mới"),
      step1El,
      step2El);

    const closeAddForm = () => {
      newNameIn.value = "";
      lastAutoName = "";
      newIdIn.value = "";
      newUrlIn.value = "";
      lastAutoUrl = "";
      newKeyField.reset();
      newModelIn.value = "";
      newAgentIn.value = "";
      newPresetSel.value = "openai_compat";
      syncAddFormTemplate(false);
      syncNewScopePill();
      addForm.hidden = true;
      step1El.hidden = false;
      step2El.hidden = true;
    };

    const addSourceBtn = h("button", {
      id: "ai-add-source-btn",
      type: "button",
      class: "btn primary sm",
      onclick: () => {
        if (addForm.hidden) {
          step1El.hidden = false;
          step2El.hidden = true;
          addForm.hidden = false;
        } else {
          closeAddForm();
        }
      },
    }, "+ Thêm nguồn AI");

    step1CancelBtn.addEventListener("click", closeAddForm);
    newCancelBtn.addEventListener("click", closeAddForm);

    newSaveBtn.addEventListener("click", async () => {
      const nameVal = newNameIn.value.trim();
      if (!nameVal) {
        if (ctx.toast) ctx.toast("Vui lòng nhập tên nguồn AI.", 4000);
        return;
      }
      const idVal = newIdIn.value.trim();
      if (idVal) {
        if (!/^[a-zA-Z0-9_-]{1,64}$/.test(idVal)) {
          if (ctx.toast) ctx.toast("Mã nguồn (ID) chỉ được dùng chữ cái, số, gạch dưới (_) hoặc gạch ngang (-), tối đa 64 ký tự.", 4500);
          return;
        }
        if (isPresetId(idVal) || hasOwn(byId, idVal)) {
          if (ctx.toast) ctx.toast("Mã nguồn (ID) đã tồn tại: " + idVal, 4500);
          return;
        }
      }

      const tpl = findAddTemplate(newPresetSel.value || "openai_compat");
      const isHaTpl = tpl.type === "home_assistant";
      const urlVal = newUrlIn.value.trim();
      const modelVal = newModelIn.value.trim();
      const agentVal = newAgentIn.value.trim();
      const keyVal = newKeyField.input.value.trim();

      const body = {
        type: isHaTpl ? "home_assistant" : "openai_compat",
        provider: tpl.id,
        name: nameVal,
      };
      if (idVal) body.id = idVal;

      if (isHaTpl) {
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
          if (!urlVal) {
            if (ctx.toast) ctx.toast("Vui lòng nhập Base URL.", 4000);
            return;
          }
          body.base_url = urlVal;
          if (keyVal) body.api_key = keyVal;
        }
      } else {
        if (!urlVal) {
          if (ctx.toast) ctx.toast("Vui lòng nhập Base URL.", 4000);
          return;
        }
        body.base_url = urlVal;
        body.model = modelVal;
        if (keyVal) body.api_key = keyVal;
      }

      newSaveBtn.disabled = true;
      let res;
      try {
        res = await runWithRequiredConfirm(ctx, "/api/ai/sources", "POST", body, "Xác nhận thêm nguồn AI mới");
      } finally {
        newSaveBtn.disabled = false;
      }
      if (!res) return;
      if (res.error) {
        if (ctx.toast) ctx.toast("Thêm nguồn lỗi: " + formatAiError(res.error), 5000);
        return;
      }
      const item = (res && res.source && typeof res.source === "object" && res.source.id) ? res.source : res;
      const newId = String((item && item.id) || "");
      if (!newId) {
        if (ctx.toast) ctx.toast("Phản hồi máy chủ thiếu ID nguồn AI.", 4500);
        return;
      }
      if (hasOwn(byId, newId)) {
        if (ctx.toast) ctx.toast("Mã nguồn (ID) đã tồn tại: " + newId, 4500);
        return;
      }
      const resolvedUrl = typeof item.base_url === "string" ? item.base_url : (body.base_url || "");
      const resolvedName = (item.name && String(item.name).trim())
        || (item.label && String(item.label).trim())
        || nameVal;
      let resolvedModel = isHaTpl ? "" : modelVal;
      if (typeof item.model === "string") resolvedModel = item.model;
      let resolvedAgent = isHaTpl ? agentVal : "";
      if (typeof item.agent_id === "string") resolvedAgent = item.agent_id;
      const resolvedIsLan = typeof item.is_lan === "boolean"
        ? item.is_lan
        : (isHaTpl || isLocalOrLanUrl(resolvedUrl));
      const newSrc = Object.assign({}, item, {
        id: newId,
        is_preset: false,
        _fromServer: true,
        type: normalizeSourceType(item.type, body.type),
        provider: item.provider ? String(item.provider) : tpl.id,
        name: String(resolvedName),
        base_url: resolvedUrl,
        model: resolvedModel,
        agent_id: resolvedAgent,
        has_key: item.has_key !== undefined ? Boolean(item.has_key) : Boolean(keyVal),
        key_hint: item.key_hint ? String(item.key_hint) : "",
        state: item.state ? String(item.state) : "ok",
        is_lan: resolvedIsLan,
        uses_supervisor: Boolean(item.uses_supervisor),
      });
      sources.push(newSrc);
      byId[newSrc.id] = newSrc;
      if (hasOwn(res, "default_source_id") && res.default_source_id) {
        defaultId = String(res.default_source_id);
      } else if (res.is_default || item.is_default) {
        defaultId = newSrc.id;
      }
      closeAddForm();
      expandedId = "";
      autoReplyLoaded = false;
      rebuildSourcesUi();
      if (ctx.toast) ctx.toast("Đã thêm nguồn AI " + newSrc.name);
      if (typeof ctx.renderSettings === "function") ctx.renderSettings("set-ai");
    });

    const srcToolbar = h("div", { class: "ai-src-toolbar" },
      h("h3", {}, "Danh sách nguồn AI"),
      addSourceBtn);

    rebuildSourcesUi();

    const activeSubTab = (ctx.S && ctx.S.aiSubTab === "autoreply") ? "autoreply" : "sources";
    const sourcesPanel = h("div", { id: "ai-sources-panel", hidden: activeSubTab !== "sources" },
      block1,
      srcToolbar,
      addForm,
      sourceCardsWrap);
    const autoReplyPanel = h("div", { id: "ai-autoreply-panel", hidden: activeSubTab !== "autoreply" });

    let tabSourcesBtn = null;
    let tabAutoReplyBtn = null;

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

    return h("div", { id: "set-ai", class: "ai-settings", "data-account": (ctx && ctx.S && ctx.S.uid) ? String(ctx.S.uid) : "" },
      h("div", { class: "ai-settings-hdr" },
        h("h2", {}, "AI & API Keys"),
        h("p", { class: "inote" }, "Mỗi tài khoản lưu riêng nguồn AI, khoá kết nối (Gemini, OpenAI, Máy chủ riêng, Ollama, Home Assistant, nguồn tuỳ biến) và cấu hình tự trả lời.")),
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
    const isMobile = Boolean(st && st.session_mode === "mobile");
    const versionText = (st && st.version) ? String(st.version) : "Chưa rõ";
    const pcSess = st && st.sessions && st.sessions.pc_web;
    const pcClient = String((pcSess && pcSess.client) || (st && st.client) || "").toLowerCase();
    const pcLabel = pcClient === "web" ? "Phiên Web" : pcClient === "pc" ? "Phiên PC" : "Phiên PC/Web";
    const pcLoggedIn = pcSess ? Boolean(pcSess.logged_in) : Boolean(st && st.login);
    const loginText = st ? (pcLoggedIn ? "Đã đăng nhập" : "Chưa đăng nhập") : "Chưa có thông tin";
    const phoneSess = st && st.sessions && st.sessions.phone;
    let phoneText = "";
    if (phoneSess || isMobile) {
      const expired = Boolean(phoneSess && (phoneSess.expired_code || phoneSess.last_error === "expired" || phoneSess.last_error === "session_rejected"));
      if (expired) phoneText = "Hết hạn";
      else if (phoneSess && phoneSess.pending_otp) phoneText = "Đang xác minh";
      else if (phoneSess && phoneSess.logged_in) phoneText = phoneSess.connected ? "Đã kết nối" : "Đã đăng nhập";
      else phoneText = "Chưa đăng nhập";
    }
    let wsText = "Chưa có thông tin";
    if (st && st.ws) {
      if (st.ws.active || st.ws.state === "connected") wsText = isMobile ? "Đã kết nối (Socket Điện thoại)" : "Đang kết nối (WebSocket)";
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
        !isMobile ? h("dt", {}, pcLabel) : null,
        !isMobile ? h("dd", {}, loginText) : null,
        (phoneSess || isMobile) ? h("dt", {}, "Phiên Điện thoại") : null,
        (phoneSess || isMobile) ? h("dd", {}, phoneText) : null,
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
      openAboutDialog,
    };
  }
})();
