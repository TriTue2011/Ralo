/* Ralo — Cấu hình AI tự trả lời (P2a), Kho dữ liệu theo phạm trù & Nhật ký.
   Thuần JS ES2020 (tương thích Safari 15 macOS), chỉ dựng DOM qua h()/textContent, không script inline. */
(() => {
  "use strict";

  const hasOwn = (obj, k) => Boolean(obj && Object.prototype.hasOwnProperty.call(obj, k));
  const ONLINE_ERROR_MAP = {
    dang_dong_bo: "Kho online đang đồng bộ, vui lòng đợi.",
    nguon_khong_ho_tro_dong_bo: "Nguồn này không hỗ trợ đồng bộ trực tuyến.",
    can_javascript: "Trang cần JavaScript, chưa đọc được.",
    chua_ho_tro_pdf: "Chưa hỗ trợ đọc tệp PDF.",
    ai_than_qua_lon: "Trang vượt quá giới hạn dung lượng 5 MB.",
    ai_het_gio: "Tải trang quá thời gian chờ.",
    ai_chuyen_huong_bi_chan: "Chuyển hướng tới địa chỉ không hợp lệ hoặc nội bộ bị chặn.",
    phai_chon_it_nhat_mot_nguon: "Phải bật ít nhất một nguồn (Kho dữ liệu KB hoặc Công cụ MCP).",
  };

  function formatErrorText(v) {
    const raw = String(v == null ? "" : v).trim();
    if (raw && hasOwn(ONLINE_ERROR_MAP, raw)) {
      return ONLINE_ERROR_MAP[raw];
    }
    if (typeof window !== "undefined" && window.RaloErrors && typeof window.RaloErrors.text === "function") {
      return window.RaloErrors.text(v);
    }
    return String(v == null ? "" : v);
  }
  const MAX_KB_FILE_BYTES = 262144;
  const MAX_COOLDOWN_S = 86400;

  const STOPWORDS = {
    a: true,
    anh: true,
    ban: true,
    chao: true,
    chi: true,
    cho: true,
    co: true,
    cua: true,
    em: true,
    gi: true,
    khong: true,
    la: true,
    minh: true,
    nao: true,
    nhe: true,
    oi: true,
    the: true,
    thi: true,
    toi: true,
    va: true,
    vay: true,
    xin: true,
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

  function makeSection(ctx, id, title, ...kids) {
    if (ctx && typeof ctx.section === "function") {
      return ctx.section.apply(null, [id, title].concat(kids));
    }
    return ctx.h("div", { class: "card", id: id }, ctx.h("h3", {}, title), kids);
  }

  function foldText(s) {
    return String(s || "")
      .normalize("NFD")
      .replace(/[\u0300-\u036f]/g, "")
      .replace(/đ/g, "d")
      .replace(/Đ/g, "D")
      .toLowerCase()
      .trim();
  }

  function tokenizeFolded(folded) {
    if (!folded) return [];
    const parts = folded.split(/[^a-z0-9]+/);
    const out = [];
    for (let i = 0; i < parts.length; i++) {
      if (parts[i]) out.push(parts[i]);
    }
    return out;
  }

  function uniqueTokens(tokens) {
    const seen = Object.create(null);
    const out = [];
    for (let i = 0; i < tokens.length; i++) {
      const t = tokens[i];
      if (!seen[t]) {
        seen[t] = true;
        out.push(t);
      }
    }
    return out;
  }

  function extractQueryTokens(query) {
    const folded = foldText(query);
    const all = uniqueTokens(tokenizeFolded(folded));
    if (all.length === 0) return [];
    const content = [];
    for (let i = 0; i < all.length; i++) {
      const tok = all[i];
      if (tok.length >= 2 && !hasOwn(STOPWORDS, tok)) {
        content.push(tok);
      }
    }
    if (content.length > 0) return content;
    const len2 = [];
    for (let i = 0; i < all.length; i++) {
      if (all[i].length >= 2) len2.push(all[i]);
    }
    return len2.length > 0 ? len2 : all;
  }

  function normalizeScopeList(raw) {
    if (!Array.isArray(raw)) return [];
    const seen = Object.create(null);
    const out = [];
    for (let i = 0; i < raw.length; i++) {
      const id = String(raw[i] || "").trim();
      if (id && !seen[id]) {
        seen[id] = true;
        out.push(id);
      }
    }
    return out;
  }

  function normalizeMcpServer(raw) {
    const s = (raw && typeof raw === "object") ? raw : {};
    const rawT = Number(s.timeout_s);
    const timeout_s = (
      s.timeout_s !== undefined &&
      s.timeout_s !== null &&
      s.timeout_s !== "" &&
      Number.isFinite(rawT)
    ) ? Math.max(1, Math.min(60, Math.round(rawT))) : 15;
    return {
      id: String(s.id || "").trim(),
      name: String(s.name || s.ten || "").trim(),
      url: String(s.url || "").trim(),
      allow_private: Boolean(s.allow_private),
      timeout_s: timeout_s,
      has_auth: Boolean(s.has_auth),
      auth_hint: String(s.auth_hint || ""),
    };
  }

  function normalizeRule(raw) {
    const r = (raw && typeof raw === "object") ? raw : {};
    const cheDo = (r.che_do === "goi_y" || r.che_do === "nhap_truoc") ? "goi_y" : "tu_gui";
    const isBat = r.bat !== undefined ? Boolean(r.bat) : Boolean(r.enabled);
    const mcpIdsRaw = Array.isArray(r.mcp_server_ids)
      ? r.mcp_server_ids
      : (r.mcp_server_id ? [r.mcp_server_id] : []);
    const chiNoiDung = Boolean(r.chi_noi_dung);
    const rawDungCongCu = Boolean(r.dung_cong_cu);
    const hasDungKb = hasOwn(r, "dung_kb") && r.dung_kb !== undefined && r.dung_kb !== null;
    const rawDungKb = hasDungKb ? Boolean(r.dung_kb) : !rawDungCongCu;
    const dungKb = chiNoiDung ? (rawDungKb || rawDungCongCu) : rawDungKb;
    const dungCongCu = chiNoiDung ? false : rawDungCongCu;
    return {
      bat: isBat,
      ai_source_id: String(r.ai_source_id || "").trim(),
      che_do: cheDo,
      data_scope: normalizeScopeList(r.data_scope),
      chi_noi_dung: chiNoiDung,
      dung_kb: dungKb,
      dung_cong_cu: dungCongCu,
      dung_cong_cu_kb: r.dung_cong_cu_kb === undefined ? true : Boolean(r.dung_cong_cu_kb),
      mcp_server_ids: normalizeScopeList(mcpIdsRaw),
    };
  }

  function normalizeSpecificRule(raw) {
    const base = normalizeRule(raw);
    const r = (raw && typeof raw === "object") ? raw : {};
    const label = String(r.label || r.ten || r.name || "").trim();
    return {
      id: String(r.id || "").trim(),
      label: label,
      ten: label,
      bat: base.bat,
      ai_source_id: base.ai_source_id,
      che_do: base.che_do,
      data_scope: base.data_scope,
      chi_noi_dung: base.chi_noi_dung,
      dung_kb: base.dung_kb,
      dung_cong_cu: base.dung_cong_cu,
      dung_cong_cu_kb: base.dung_cong_cu_kb,
      mcp_server_ids: base.mcp_server_ids,
    };
  }

  function serializeSpecificRuleForPut(raw) {
    const norm = normalizeSpecificRule(raw);
    return {
      id: norm.id,
      label: norm.label,
      bat: norm.bat,
      ai_source_id: norm.ai_source_id,
      che_do: norm.che_do,
      data_scope: norm.data_scope,
      chi_noi_dung: norm.chi_noi_dung,
      dung_kb: norm.dung_kb,
      dung_cong_cu: norm.dung_cong_cu,
      dung_cong_cu_kb: norm.dung_cong_cu_kb,
      mcp_server_ids: norm.mcp_server_ids,
    };
  }

  function buildScopedPath(ctx, path) {
    if (typeof path !== "string" || path.indexOf("/") !== 0) return path;
    const uid = (ctx && ctx.S && ctx.S.uid) ? String(ctx.S.uid).trim() : "";
    if (!uid || /[?&]account=/.test(path)) return path;
    return path + (path.indexOf("?") === -1 ? "?" : "&") + "account=" + encodeURIComponent(uid);
  }

  function comparePickerEntries(a, b) {
    const ka = foldText((a && (a.name || a.id)) || "");
    const kb = foldText((b && (b.name || b.id)) || "");
    if (ka < kb) return -1;
    if (ka > kb) return 1;
    const ia = String((a && a.id) || "");
    const ib = String((b && b.id) || "");
    if (ia < ib) return -1;
    if (ia > ib) return 1;
    return 0;
  }

  function extractContactsFromResponse(raw, ownUid) {
    const obj = (raw && typeof raw === "object") ? raw : {};
    const send2meId = String(obj.send2me_id || obj.send2meId || "").trim();
    const own = String(ownUid || "").trim();

    let rawFriends = [];
    if (obj.friends && Array.isArray(obj.friends.rows)) rawFriends = obj.friends.rows;
    else if (Array.isArray(obj.friends)) rawFriends = obj.friends;
    else if (Array.isArray(obj.contacts)) rawFriends = obj.contacts;
    else if (Array.isArray(obj.rows)) rawFriends = obj.rows;
    const seenFriends = Object.create(null);
    const friends = [];
    for (let i = 0; i < rawFriends.length; i++) {
      const r = rawFriends[i];
      if (!r || typeof r !== "object") continue;
      const id = (r.id === undefined || r.id === null) ? "" : String(r.id).trim();
      if (!id || hasOwn(seenFriends, id)) continue;
      if (id === own || (send2meId && id === send2meId)) continue;
      const accountKind = String(r.account_kind || "").trim().toLowerCase();
      if (
        Boolean(r.is_cloud || r.isCloud || r.is_oa || r.isOa || r.is_bot || r.isBot) ||
        accountKind === "cloud" ||
        accountKind === "oa" ||
        accountKind === "bot"
      ) {
        continue;
      }
      seenFriends[id] = true;
      const name = String(r.name || r.display_name || r.displayName || r.zalo_name || r.label || "").trim() || id;
      friends.push({
        id: id,
        name: name,
        avatar: String(r.avatar || ""),
      });
    }

    let rawGroups = [];
    if (obj.groups && Array.isArray(obj.groups.rows)) rawGroups = obj.groups.rows;
    else if (Array.isArray(obj.groups)) rawGroups = obj.groups;
    const seenGroups = Object.create(null);
    const groups = [];
    for (let i = 0; i < rawGroups.length; i++) {
      const g = rawGroups[i];
      if (!g || typeof g !== "object") continue;
      const id = (g.id === undefined || g.id === null) ? "" : String(g.id).trim();
      if (!id || hasOwn(seenGroups, id)) continue;
      seenGroups[id] = true;
      const name = String(g.name || g.display_name || g.displayName || g.label || "").trim() || id;
      groups.push({
        id: id,
        name: name,
        avatar: String(g.avatar || ""),
        member_count: Number(g.member_count || 0) || 0,
      });
    }

    friends.sort(comparePickerEntries);
    groups.sort(comparePickerEntries);
    return { friends: friends, groups: groups };
  }

  function extractGroupThreadsFromConversations(raw) {
    const list = Array.isArray(raw) ? raw : (raw && Array.isArray(raw.threads) ? raw.threads : []);
    const seen = Object.create(null);
    const groups = [];
    for (let i = 0; i < list.length; i++) {
      const t = list[i];
      if (!t || typeof t !== "object") continue;
      if (t.thread_type !== "group" && t.type !== "group") continue;
      const rawId = (t.thread_id !== undefined && t.thread_id !== null && String(t.thread_id).trim() !== "")
        ? t.thread_id
        : t.id;
      const id = (rawId === undefined || rawId === null) ? "" : String(rawId).trim();
      if (!id || hasOwn(seen, id)) continue;
      seen[id] = true;
      const name = String(t.name || t.label || "").trim() || id;
      groups.push({
        id: id,
        name: name,
        avatar: String(t.avatar || ""),
        member_count: Number(t.member_count || 0) || 0,
      });
    }
    groups.sort(comparePickerEntries);
    return groups;
  }

  function filterPickerEntries(entries, query) {
    const list = Array.isArray(entries) ? entries : [];
    const qFold = foldText(query);
    if (!qFold) return list.slice();
    const rawTokens = qFold.split(/\s+/);
    const tokens = [];
    for (let i = 0; i < rawTokens.length; i++) {
      if (rawTokens[i]) tokens.push(rawTokens[i]);
    }
    if (tokens.length === 0) return list.slice();
    const out = [];
    for (let i = 0; i < list.length; i++) {
      const entry = list[i];
      if (!entry || typeof entry !== "object") continue;
      const hay = foldText(entry.name) + " " + foldText(entry.id);
      let ok = true;
      for (let j = 0; j < tokens.length; j++) {
        if (hay.indexOf(tokens[j]) === -1) {
          ok = false;
          break;
        }
      }
      if (ok) out.push(entry);
    }
    return out;
  }

  function normalizeConfig(raw) {
    const src = (raw && typeof raw === "object" && raw.config && typeof raw.config === "object")
      ? raw.config
      : ((raw && typeof raw === "object") ? raw : {});

    const rawCdSrc = src.cooldown_s !== undefined ? src.cooldown_s : src.cooldown_giay;
    const rawCooldown = Number(rawCdSrc);
    const cooldown_s = (
      rawCdSrc !== undefined &&
      rawCdSrc !== null &&
      rawCdSrc !== "" &&
      Number.isFinite(rawCooldown) &&
      rawCooldown >= 0
    ) ? Math.min(MAX_COOLDOWN_S, rawCooldown) : 30;

    const rawMinConf = Number(src.min_confidence);
    const min_confidence = (
      src.min_confidence !== undefined &&
      src.min_confidence !== null &&
      src.min_confidence !== "" &&
      Number.isFinite(rawMinConf) &&
      rawMinConf >= 0 &&
      rawMinConf <= 1
    ) ? rawMinConf : 0.25;

    const rawMaxDelay = Number(src.max_tre_giay);
    const max_tre_giay = (
      src.max_tre_giay !== undefined &&
      src.max_tre_giay !== null &&
      Number.isFinite(rawMaxDelay) &&
      rawMaxDelay >= 0
    ) ? rawMaxDelay : 0;

    const specificUsersRaw = Array.isArray(src.nguoi_cu_the) ? src.nguoi_cu_the : [];
    const nguoi_cu_the = [];
    for (let i = 0; i < specificUsersRaw.length; i++) {
      nguoi_cu_the.push(normalizeSpecificRule(specificUsersRaw[i]));
    }

    const specificGroupsRaw = Array.isArray(src.nhom) ? src.nhom : [];
    const nhom = [];
    for (let i = 0; i < specificGroupsRaw.length; i++) {
      nhom.push(normalizeSpecificRule(specificGroupsRaw[i]));
    }

    const mcpRaw = Array.isArray(src.mcp_servers) ? src.mcp_servers : [];
    const mcp_servers = [];
    const seenMcp = Object.create(null);
    for (let i = 0; i < mcpRaw.length; i++) {
      const srv = normalizeMcpServer(mcpRaw[i]);
      if (!srv.id || seenMcp[srv.id]) continue;
      seenMcp[srv.id] = true;
      mcp_servers.push(srv);
    }

    return {
      bat_tong: Boolean(src.bat_tong),
      gui_cau_chua_du_thong_tin: src.gui_cau_chua_du_thong_tin !== false,
      cooldown_s: cooldown_s,
      min_confidence: min_confidence,
      max_tre_giay: max_tre_giay,
      mcp_servers: mcp_servers,
      nguoi_la: normalizeRule(src.nguoi_la),
      danh_ba: normalizeRule(src.danh_ba),
      nguoi_cu_the: nguoi_cu_the,
      nhom: nhom,
    };
  }

  function filterScopesForGroup(categories, groupKind) {
    const list = Array.isArray(categories) ? categories : [];
    if (groupKind === "nguoi_la") {
      const out = [];
      for (let i = 0; i < list.length; i++) {
        if (list[i] && list[i].cong_khai === true) out.push(list[i]);
      }
      return out;
    }
    return list.slice();
  }

  function matchGroupRule(config, incoming) {
    const cfg = normalizeConfig(config);
    if (!cfg.bat_tong) {
      return {
        match: false,
        matched: false,
        groupKind: "",
        group_kind: "",
        publicOnly: false,
        rule: null,
        reason: "bat_tong_tat",
      };
    }
    if (!incoming || typeof incoming !== "object") {
      return {
        match: false,
        matched: false,
        groupKind: "",
        group_kind: "",
        publicOnly: false,
        rule: null,
        reason: "khong_co_tin_nhan",
      };
    }

    if (incoming.is_self || incoming.isSelf || incoming.from_me || incoming.fromMe || incoming.self) {
      return { match: false, matched: false, groupKind: "", group_kind: "", publicOnly: false, rule: null, reason: "self_message" };
    }
    const senderKind = String(incoming.sender_kind || incoming.senderKind || "").toLowerCase();
    const threadKind = String(incoming.thread_kind || incoming.threadKind || "").toLowerCase();
    const threadId = String(incoming.thread_id || incoming.threadId || incoming.group_id || incoming.groupId || incoming.peer_id || "").trim();
    const senderId = String(incoming.sender_id || incoming.senderId || incoming.uid || incoming.user_id || "").trim();

    if (incoming.is_bot || incoming.isBot || senderKind === "bot" || threadKind === "bot") {
      return { match: false, matched: false, groupKind: "", group_kind: "", publicOnly: false, rule: null, reason: "bot" };
    }
    if (incoming.is_oa || incoming.isOa || senderKind === "oa" || threadKind === "oa") {
      return { match: false, matched: false, groupKind: "", group_kind: "", publicOnly: false, rule: null, reason: "oa" };
    }
    if (incoming.is_cloud || incoming.isCloud || senderKind === "cloud" || threadKind === "cloud" || threadId === "cloud") {
      return { match: false, matched: false, groupKind: "", group_kind: "", publicOnly: false, rule: null, reason: "cloud" };
    }
    if (incoming.queued || incoming.is_queued || incoming.isQueued || incoming.is_history || incoming.from_queue || incoming.tu_hang_cho) {
      return { match: false, matched: false, groupKind: "", group_kind: "", publicOnly: false, rule: null, reason: "queued" };
    }
    if (cfg.max_tre_giay > 0 && typeof incoming.tre_giay === "number" && incoming.tre_giay > cfg.max_tre_giay) {
      return { match: false, matched: false, groupKind: "", group_kind: "", publicOnly: false, rule: null, reason: "too_old" };
    }

    const msgType = String(incoming.kind || incoming.msg_type || incoming.type || "").toLowerCase();
    if (msgType && msgType !== "text" && msgType !== "chat" && msgType !== "webchat") {
      return { match: false, matched: false, groupKind: "", group_kind: "", publicOnly: false, rule: null, reason: "non_text" };
    }
    const text = typeof incoming.text === "string"
      ? incoming.text
      : (typeof incoming.content === "string" ? incoming.content : "");
    if (!text.trim()) {
      return { match: false, matched: false, groupKind: "", group_kind: "", publicOnly: false, rule: null, reason: "non_text" };
    }

    const threadType = String(incoming.thread_type || incoming.threadType || "").toLowerCase();
    const isGroup = Boolean(
      incoming.is_group ||
      incoming.isGroup ||
      threadType === "group" ||
      incoming.group_id ||
      incoming.groupId
    );

    // 1. Người cụ thể (ưu tiên cao nhất)
    for (let i = 0; i < cfg.nguoi_cu_the.length; i++) {
      const item = cfg.nguoi_cu_the[i];
      if (!item.id) continue;
      if ((senderId && item.id === senderId) || (!isGroup && threadId && item.id === threadId)) {
        if (!item.bat) {
          return {
            match: false,
            matched: false,
            groupKind: "nguoi_cu_the",
            group_kind: "nguoi_cu_the",
            publicOnly: false,
            rule: item,
            reason: "rule_disabled",
          };
        }
        return {
          match: true,
          matched: true,
          groupKind: "nguoi_cu_the",
          group_kind: "nguoi_cu_the",
          publicOnly: false,
          rule: item,
          reason: "matched",
        };
      }
    }

    // 2. Nhóm cụ thể
    if (isGroup) {
      const grpId = String(incoming.group_id || incoming.groupId || threadId).trim();
      for (let i = 0; i < cfg.nhom.length; i++) {
        const grp = cfg.nhom[i];
        if (!grp.id) continue;
        if (grpId && grp.id === grpId) {
          if (!grp.bat) {
            return {
              match: false,
              matched: false,
              groupKind: "nhom",
              group_kind: "nhom",
              publicOnly: false,
              rule: grp,
              reason: "rule_disabled",
            };
          }
          return {
            match: true,
            matched: true,
            groupKind: "nhom",
            group_kind: "nhom",
            publicOnly: false,
            rule: grp,
            reason: "matched",
          };
        }
      }
      return {
        match: false,
        matched: false,
        groupKind: "nhom",
        group_kind: "nhom",
        publicOnly: false,
        rule: null,
        reason: "no_group_rule",
      };
    }

    // 3. Danh bạ
    const contactStatus = String(incoming.contact_status || incoming.contactStatus || "").toLowerCase();
    const isStrangerExplicit = incoming.is_stranger === true || incoming.isStranger === true || contactStatus === "stranger";
    const isFriend = !isStrangerExplicit && Boolean(
      incoming.is_friend ||
      incoming.isFriend ||
      incoming.in_contacts ||
      incoming.inContacts ||
      incoming.is_contact ||
      incoming.isContact ||
      contactStatus === "friend" ||
      incoming.group_kind === "danh_ba" ||
      incoming.is_stranger === false ||
      incoming.isStranger === false
    );
    if (isFriend) {
      if (!cfg.danh_ba.bat) {
        return {
          match: false,
          matched: false,
          groupKind: "danh_ba",
          group_kind: "danh_ba",
          publicOnly: false,
          rule: cfg.danh_ba,
          reason: "rule_disabled",
        };
      }
      return {
        match: true,
        matched: true,
        groupKind: "danh_ba",
        group_kind: "danh_ba",
        publicOnly: false,
        rule: cfg.danh_ba,
        reason: "matched",
      };
    }

    // 4. Người lạ (bắt buộc publicOnly: true)
    if (!cfg.nguoi_la.bat) {
      return {
        match: false,
        matched: false,
        groupKind: "nguoi_la",
        group_kind: "nguoi_la",
        publicOnly: true,
        rule: cfg.nguoi_la,
        reason: "rule_disabled",
      };
    }
    return {
      match: true,
      matched: true,
      groupKind: "nguoi_la",
      group_kind: "nguoi_la",
      publicOnly: true,
      rule: cfg.nguoi_la,
      reason: "matched",
    };
  }

  function extractDocChunks(doc) {
    if (!doc) return [];
    if (typeof doc === "string") {
      return doc.trim() ? [{ filename: "", text: doc.trim() }] : [];
    }
    const fname = String(doc.filename || doc.name || "");
    if (Array.isArray(doc.chunks) && doc.chunks.length > 0) {
      const out = [];
      for (let i = 0; i < doc.chunks.length; i++) {
        const ch = doc.chunks[i];
        const t = typeof ch === "string" ? ch : String((ch && (ch.text || ch.content)) || "");
        if (t.trim()) out.push({ filename: fname, text: t.trim() });
      }
      return out;
    }
    const rawText = String(doc.content || doc.text || "");
    if (!rawText.trim()) return [];
    const blocks = rawText.split(/\n\s*\n+/);
    const out = [];
    for (let i = 0; i < blocks.length; i++) {
      const blk = blocks[i].trim();
      if (!blk) continue;
      if (blk.length <= 450) {
        out.push({ filename: fname, text: blk });
      } else {
        const lines = blk.split(/\n+/);
        let buf = "";
        for (let j = 0; j < lines.length; j++) {
          const line = lines[j].trim();
          if (!line) continue;
          if (buf && (buf.length + line.length + 1) > 450) {
            out.push({ filename: fname, text: buf });
            buf = line;
          } else {
            buf = buf ? (buf + "\n" + line) : line;
          }
        }
        if (buf) out.push({ filename: fname, text: buf });
      }
    }
    return out;
  }

  function scoreTextMatch(queryTokens, queryFolded, targetText) {
    const folded = foldText(targetText);
    if (!folded || queryTokens.length === 0) return { score: 0, hits: 0 };
    const tokens = tokenizeFolded(folded);
    const tokenSet = Object.create(null);
    for (let i = 0; i < tokens.length; i++) tokenSet[tokens[i]] = true;
    const condensed = folded.replace(/[^a-z0-9]/g, "");

    let hits = 0;
    for (let i = 0; i < queryTokens.length; i++) {
      const q = queryTokens[i];
      if (hasOwn(tokenSet, q) || (q.length >= 4 && condensed.indexOf(q) !== -1)) {
        hits++;
      }
    }
    if (hits === 0) return { score: 0, hits: 0 };
    let score = hits / queryTokens.length;
    if (queryFolded.length >= 6 && folded.indexOf(queryFolded) !== -1) {
      score = Math.min(1, score + 0.2);
    }
    return { score: Math.min(1, score), hits: hits };
  }

  function groupDocsByCat(docsOrMap) {
    if (!docsOrMap) return {};
    if (Array.isArray(docsOrMap)) {
      const grouped = Object.create(null);
      for (let i = 0; i < docsOrMap.length; i++) {
        const doc = docsOrMap[i];
        if (!doc || !doc.category_id) continue;
        if (!grouped[doc.category_id]) grouped[doc.category_id] = [];
        grouped[doc.category_id].push(doc);
      }
      return grouped;
    }
    return typeof docsOrMap === "object" ? docsOrMap : {};
  }

  const KB_SOURCE_DEFS = {
    upload: {
      type: "upload",
      label: "Upload cục bộ",
      badge: "Upload cục bộ",
      optionLabel: "Upload cục bộ (.txt / .md)",
      pillClass: "pill",
      p2b: false,
    },
    mcp: {
      type: "mcp",
      label: "MCP server · P2b",
      badge: "MCP · P2b",
      optionLabel: "MCP server (P2b)",
      pillClass: "pill muted",
      p2b: true,
    },
    drive: {
      type: "drive",
      label: "Google Drive · P2b",
      badge: "Google Drive · P2b",
      optionLabel: "Google Drive (P2b)",
      pillClass: "pill muted",
      p2b: true,
    },
    online: {
      type: "online",
      label: "Kho online",
      badge: "Kho online",
      optionLabel: "Kho online (Web / Tài liệu)",
      pillClass: "pill",
      p2b: false,
    },
  };

  function normalizeSourceType(raw) {
    const t = String(raw || "").trim().toLowerCase();
    return t || "upload";
  }

  function retrieveFromUploadCategory(cat, docsMap, qTokens, qFolded) {
    const docs = Array.isArray(docsMap[cat.id]) ? docsMap[cat.id] : [];
    const catMeta = String(cat.label || cat.name || "") + " " + String(cat.description || "");
    const metaMatch = scoreTextMatch(qTokens, qFolded, catMeta);

    const matchedChunks = [];
    let topChunkScore = 0;
    const catTokenHits = Object.create(null);

    for (let d = 0; d < docs.length; d++) {
      const chunks = extractDocChunks(docs[d]);
      for (let c = 0; c < chunks.length; c++) {
        const ch = chunks[c];
        const res = scoreTextMatch(qTokens, qFolded, ch.text);
        if (res.hits > 0) {
          const chFolded = foldText(ch.text);
          const chToks = tokenizeFolded(chFolded);
          const chSet = Object.create(null);
          for (let k = 0; k < chToks.length; k++) chSet[chToks[k]] = true;
          const chCond = chFolded.replace(/[^a-z0-9]/g, "");
          for (let k = 0; k < qTokens.length; k++) {
            const qt = qTokens[k];
            if (hasOwn(chSet, qt) || (qt.length >= 4 && chCond.indexOf(qt) !== -1)) {
              catTokenHits[qt] = true;
            }
          }
          if (res.score > topChunkScore) topChunkScore = res.score;
          matchedChunks.push({
            category_id: cat.id,
            category_label: cat.label || cat.name || cat.id,
            filename: ch.filename,
            text: ch.text,
            score: Number(res.score.toFixed(3)),
          });
        }
      }
    }

    if (matchedChunks.length === 0) {
      return {
        ready: true,
        chunks: [],
        confidence: 0,
        topChunkScore: 0,
      };
    }

    matchedChunks.sort((a, b) => b.score - a.score);
    const uniqueHitCount = Object.keys(catTokenHits).length;
    const aggregateScore = uniqueHitCount / qTokens.length;
    let catConf = Math.max(topChunkScore, aggregateScore);
    if (metaMatch.hits > 0) {
      catConf = Math.min(1, catConf + 0.08 * metaMatch.score);
    }
    catConf = Number(Math.min(1, catConf).toFixed(3));

    return {
      ready: true,
      chunks: matchedChunks,
      confidence: catConf,
      topChunkScore: topChunkScore,
    };
  }

  function makeP2bPlaceholderAdapter(sourceType) {
    return {
      type: sourceType,
      ready: false,
      note: "Nguồn này cần P2b để truy hồi trực tiếp",
      retrieve: function () {
        return {
          ready: false,
          unavailable: true,
          reason: "nguon_can_p2b",
          message: "Nguồn này cần P2b",
        };
      },
    };
  }

  const KB_SOURCE_ADAPTERS = Object.create(null);
  KB_SOURCE_ADAPTERS.upload = {
    type: "upload",
    ready: true,
    retrieve: function (ctxArg) {
      const a = ctxArg || {};
      return retrieveFromUploadCategory(a.category, a.docsMap, a.queryTokens, a.queryFolded);
    },
  };
  KB_SOURCE_ADAPTERS.mcp = makeP2bPlaceholderAdapter("mcp");
  KB_SOURCE_ADAPTERS.drive = makeP2bPlaceholderAdapter("drive");
  KB_SOURCE_ADAPTERS.online = {
    type: "online",
    ready: true,
    retrieve: function (ctxArg) {
      const a = ctxArg || {};
      return retrieveFromUploadCategory(a.category, a.docsMap, a.queryTokens, a.queryFolded);
    },
  };

  function registerSourceAdapter(sourceType, adapter) {
    if (typeof sourceType !== "string" || !sourceType.trim()) {
      throw new Error("sourceType phải là chuỗi không rỗng");
    }
    if (!adapter || typeof adapter.retrieve !== "function") {
      throw new Error("adapter phải có hàm retrieve()");
    }
    const key = sourceType.trim().toLowerCase();
    KB_SOURCE_ADAPTERS[key] = adapter;
    return KB_SOURCE_ADAPTERS[key];
  }

  function listSourceTypes() {
    const keys = [];
    const seen = Object.create(null);
    const defKeys = Object.keys(KB_SOURCE_DEFS);
    for (let i = 0; i < defKeys.length; i++) {
      const k = defKeys[i];
      if (!seen[k]) {
        seen[k] = true;
        keys.push(k);
      }
    }
    const adapterKeys = Object.keys(KB_SOURCE_ADAPTERS);
    for (let i = 0; i < adapterKeys.length; i++) {
      const k = adapterKeys[i];
      if (!seen[k]) {
        seen[k] = true;
        keys.push(k);
      }
    }
    const out = [];
    for (let i = 0; i < keys.length; i++) {
      const k = keys[i];
      const def = hasOwn(KB_SOURCE_DEFS, k) ? KB_SOURCE_DEFS[k] : null;
      const adapter = hasOwn(KB_SOURCE_ADAPTERS, k) ? KB_SOURCE_ADAPTERS[k] : null;
      out.push({
        type: k,
        label: (def && def.label) || (adapter && adapter.label) || k,
        badge: (def && def.badge) || (def && def.label) || k,
        optionLabel: (def && def.optionLabel) || (def && def.label) || k,
        ready: Boolean(adapter && adapter.ready !== false),
        note: (adapter && adapter.note) || "",
      });
    }
    return out;
  }

  function retrieveLocal(categories, docsByCat, query, allowedScope, publicOnly, minConfidence) {
    const minConf = (typeof minConfidence === "number" && Number.isFinite(minConfidence)) ? minConfidence : 0.25;
    const cats = Array.isArray(categories) ? categories : [];
    const docsMap = groupDocsByCat(docsByCat);
    const qTokens = extractQueryTokens(query);
    const qFolded = foldText(query);

    if (qTokens.length === 0) {
      return {
        grounded: false,
        confidence: 0,
        routed_category_id: "",
        routed_category_label: "",
        snippets: [],
        reason: "empty_query",
      };
    }

    let allowMap = null;
    if (Array.isArray(allowedScope)) {
      if (allowedScope.length === 0) {
        return {
          grounded: false,
          confidence: 0,
          routed_category_id: "",
          routed_category_label: "",
          snippets: [],
          reason: "empty_scope",
        };
      }
      allowMap = Object.create(null);
      for (let i = 0; i < allowedScope.length; i++) {
        const sid = String(allowedScope[i] || "").trim();
        if (sid) allowMap[sid] = true;
      }
    }

    const eligibleCats = [];
    for (let i = 0; i < cats.length; i++) {
      const cat = cats[i];
      if (!cat || !cat.id) continue;
      if (publicOnly && cat.cong_khai !== true) continue;
      if (allowMap && !hasOwn(allowMap, cat.id)) continue;
      eligibleCats.push(cat);
    }

    if (eligibleCats.length === 0) {
      return {
        grounded: false,
        confidence: 0,
        routed_category_id: "",
        routed_category_label: "",
        snippets: [],
        reason: "no_eligible_categories",
      };
    }

    let best = null;
    let firstUnavailable = null;
    let anyReadyAttempted = false;

    for (let i = 0; i < eligibleCats.length; i++) {
      const cat = eligibleCats[i];
      const sourceType = normalizeSourceType(cat.source_type);
      const adapter = hasOwn(KB_SOURCE_ADAPTERS, sourceType) ? KB_SOURCE_ADAPTERS[sourceType] : null;
      if (!adapter || typeof adapter.retrieve !== "function") {
        if (!firstUnavailable) {
          firstUnavailable = {
            category: cat,
            reason: "nguon_can_p2b",
            message: "Nguồn này cần P2b",
          };
        }
        continue;
      }

      const res = adapter.retrieve({
        category: cat,
        docsMap: docsMap,
        docs: Array.isArray(docsMap[cat.id]) ? docsMap[cat.id] : [],
        query: String(query || ""),
        queryTokens: qTokens,
        queryFolded: qFolded,
        minConfidence: minConf,
      });

      if (!res || res.unavailable || res.ready === false || (adapter.ready === false && res.ready !== true)) {
        if (!firstUnavailable) {
          firstUnavailable = {
            category: cat,
            reason: (res && res.reason) || "nguon_can_p2b",
            message: (res && res.message) || adapter.note || "Nguồn này cần P2b",
          };
        }
        continue;
      }

      anyReadyAttempted = true;
      const rawChunks = Array.isArray(res.chunks)
        ? res.chunks
        : (Array.isArray(res.snippets) ? res.snippets : []);
      if (rawChunks.length === 0) continue;

      const catLabel = cat.label || cat.name || cat.id;
      const normChunks = [];
      for (let c = 0; c < rawChunks.length; c++) {
        const ch = rawChunks[c];
        if (!ch) continue;
        if (typeof ch === "string") {
          const strText = ch.trim();
          if (!strText) continue;
          const fbScore = Number(res.confidence != null ? res.confidence : (res.score != null ? res.score : 0));
          normChunks.push({
            category_id: cat.id,
            category_label: catLabel,
            filename: "",
            text: strText,
            score: Number.isFinite(fbScore) ? Number(Math.max(0, Math.min(1, fbScore)).toFixed(3)) : 0,
          });
          continue;
        }
        const chText = String(ch.text || ch.content || "");
        if (!chText.trim()) continue;
        const rawScore = ch.score != null
          ? Number(ch.score)
          : Number(res.confidence != null ? res.confidence : (res.score != null ? res.score : 0));
        normChunks.push({
          category_id: ch.category_id || cat.id,
          category_label: ch.category_label || catLabel,
          filename: String(ch.filename || ch.name || ""),
          text: chText,
          score: Number.isFinite(rawScore) ? Number(Math.max(0, Math.min(1, rawScore)).toFixed(3)) : 0,
        });
      }

      if (normChunks.length === 0) continue;
      normChunks.sort((a, b) => b.score - a.score);

      let catConf;
      if (typeof res.confidence === "number" && Number.isFinite(res.confidence)) {
        catConf = res.confidence;
      } else if (typeof res.score === "number" && Number.isFinite(res.score)) {
        catConf = res.score;
      } else {
        catConf = normChunks[0].score;
      }
      catConf = Number(Math.max(0, Math.min(1, catConf)).toFixed(3));

      if (!best || catConf > best.confidence) {
        best = {
          category: cat,
          confidence: catConf,
          snippets: normChunks.slice(0, 3),
        };
      }
    }

    if (!best) {
      if (!anyReadyAttempted && firstUnavailable) {
        return {
          grounded: false,
          confidence: 0,
          routed_category_id: firstUnavailable.category.id,
          routed_category_label: firstUnavailable.category.label || firstUnavailable.category.name || firstUnavailable.category.id,
          snippets: [],
          reason: firstUnavailable.reason || "nguon_can_p2b",
        };
      }
      return {
        grounded: false,
        confidence: 0,
        routed_category_id: "",
        routed_category_label: "",
        snippets: [],
        reason: "insufficient_evidence",
      };
    }

    const grounded = best.confidence >= minConf && best.snippets.length > 0;
    return {
      grounded: grounded,
      confidence: best.confidence,
      routed_category_id: best.category.id,
      routed_category_label: best.category.label || best.category.name || best.category.id,
      snippets: best.snippets,
      reason: grounded ? "grounded" : "insufficient_evidence",
    };
  }

  function getCooldownTs(map, key) {
    if (!map) return null;
    if (typeof map.get === "function") {
      const v = map.get(key);
      return typeof v === "number" ? v : null;
    }
    return typeof map[key] === "number" ? map[key] : null;
  }

  function setCooldownTs(map, key, ts) {
    if (!map) return;
    if (typeof map.set === "function") map.set(key, ts);
    else map[key] = ts;
  }

  async function simulateIncoming(arg1, arg2, arg3, arg4, arg5) {
    let config;
    let categories;
    let docsByCat;
    let incoming;
    let d;
    let isOptsForm = false;

    if (arguments.length === 1 && arg1 && typeof arg1 === "object" && (hasOwn(arg1, "message") || hasOwn(arg1, "incoming") || hasOwn(arg1, "config"))) {
      isOptsForm = true;
      config = arg1.config;
      categories = arg1.categories;
      docsByCat = arg1.docsByCat || arg1.docs;
      incoming = arg1.message || arg1.incoming;
      d = {
        cooldownMap: arg1.cooldownMap || arg1.state,
        now: arg1.now,
        nowMs: arg1.nowMs,
        callAi: arg1.callAi,
        sendMessage: arg1.sendMessage,
      };
    } else {
      config = arg1;
      categories = arg2;
      docsByCat = arg3;
      incoming = arg4;
      d = (arg5 && typeof arg5 === "object") ? arg5 : {};
    }

    const cfg = normalizeConfig(config);
    const match = matchGroupRule(cfg, incoming);
    if (!match.matched || !match.rule) {
      return {
        sent: false,
        skipped: true,
        outcome: "bo_qua",
        status: "bo_qua",
        rule_kind: match.groupKind || "",
        reason: match.reason,
        match: match,
        retrieval: null,
        reply: "",
        draft: "",
      };
    }

    const threadType = String((incoming && (incoming.thread_type || incoming.threadType)) || ((incoming && (incoming.is_group || incoming.isGroup)) ? "group" : "user"));
    const threadId = String((incoming && (incoming.thread_id || incoming.threadId || incoming.group_id || incoming.groupId || incoming.sender_id || incoming.senderId)) || "");
    const cooldownKey = threadType + ":" + threadId;
    const rawNow = typeof d.now === "function"
      ? Number(d.now())
      : (typeof d.now === "number" ? d.now : (typeof d.nowMs === "number" ? d.nowMs : Date.now()));
    const nowSec = (isOptsForm && typeof d.now === "number" && d.now < 1e11) ? rawNow : (rawNow / 1000);
    const lastSec = getCooldownTs(d.cooldownMap, cooldownKey);
    if (lastSec !== null && cfg.cooldown_s > 0 && (nowSec - lastSec) < cfg.cooldown_s) {
      return {
        sent: false,
        skipped: false,
        outcome: "cooldown",
        status: "cooldown",
        rule_kind: match.groupKind,
        reason: "cooldown_active",
        match: match,
        retrieval: null,
        reply: "",
        draft: "",
      };
    }

    const queryText = typeof incoming.text === "string" ? incoming.text : String(incoming.content || "");
    const retrieval = retrieveLocal(
      categories,
      docsByCat,
      queryText,
      match.rule.data_scope,
      match.publicOnly,
      cfg.min_confidence
    );

    if (!retrieval.grounded) {
      return {
        sent: false,
        skipped: false,
        outcome: "nhap_khong_du_du_lieu",
        status: "nhap_khong_du_du_lieu",
        rule_kind: match.groupKind,
        reason: retrieval.reason || "khong_du_du_lieu",
        match: match,
        retrieval: retrieval,
        confidence: retrieval.confidence,
        routed_category_id: retrieval.routed_category_id,
        routed_category_label: retrieval.routed_category_label,
        reply: "",
        draft: "",
      };
    }

    if (typeof d.callAi !== "function") {
      return {
        sent: false,
        skipped: false,
        outcome: "loi_ai",
        status: "loi_ai",
        rule_kind: match.groupKind,
        reason: "thieu_call_ai",
        match: match,
        retrieval: retrieval,
        confidence: retrieval.confidence,
        routed_category_id: retrieval.routed_category_id,
        routed_category_label: retrieval.routed_category_label,
        reply: "",
        draft: "",
      };
    }

    const snippetTexts = retrieval.snippets.map((sn) => String((sn && sn.text) || "")).join("\n");
    const promptText = "Dữ liệu:\n" + snippetTexts + "\n\nCâu hỏi:\n" + queryText;
    let aiResp;
    try {
      aiResp = await d.callAi({
        ai_source_id: match.rule.ai_source_id,
        source_id: match.rule.ai_source_id,
        query: queryText,
        prompt: promptText,
        incoming: incoming,
        rule: match.rule,
        retrieval: retrieval,
        snippets: retrieval.snippets,
        routed_category_id: retrieval.routed_category_id,
        routed_category_label: retrieval.routed_category_label,
        toString: function () { return this.prompt; },
      });
    } catch (e) {
      return {
        sent: false,
        skipped: false,
        outcome: "loi_ai",
        status: "loi_ai",
        rule_kind: match.groupKind,
        reason: String((e && (e.error || e.message)) || e || "loi_ai"),
        match: match,
        retrieval: retrieval,
        confidence: retrieval.confidence,
        routed_category_id: retrieval.routed_category_id,
        routed_category_label: retrieval.routed_category_label,
        reply: "",
        draft: "",
      };
    }

    const replyText = String(
      typeof aiResp === "string"
        ? aiResp
        : (aiResp && (aiResp.reply || aiResp.text || aiResp.content)) || ""
    ).trim();

    if (!replyText || replyText.indexOf("KHONG_DU_DU_LIEU") !== -1 || foldText(replyText) === "khong_du_du_lieu") {
      return {
        sent: false,
        skipped: false,
        outcome: "nhap_khong_du_du_lieu",
        status: "nhap_khong_du_du_lieu",
        rule_kind: match.groupKind,
        reason: "ai_khong_du_du_lieu",
        match: match,
        retrieval: retrieval,
        confidence: retrieval.confidence,
        routed_category_id: retrieval.routed_category_id,
        routed_category_label: retrieval.routed_category_label,
        reply: "",
        draft: "",
      };
    }

    if (match.rule.che_do === "tu_gui") {
      if (typeof d.sendMessage === "function") {
        try {
          if (isOptsForm) {
            await d.sendMessage({ thread_type: threadType, thread_id: threadId, text: replyText, message: replyText });
          } else {
            await d.sendMessage(threadType, threadId, replyText);
          }
        } catch (e) {
          return {
            sent: false,
            skipped: false,
            outcome: "loi_gui",
            status: "loi_gui",
            rule_kind: match.groupKind,
            reason: String((e && (e.error || e.message)) || e || "loi_gui"),
            match: match,
            retrieval: retrieval,
            confidence: retrieval.confidence,
            routed_category_id: retrieval.routed_category_id,
            routed_category_label: retrieval.routed_category_label,
            reply: replyText,
            draft: replyText,
          };
        }
      }
      setCooldownTs(d.cooldownMap, cooldownKey, nowSec);
      return {
        sent: true,
        skipped: false,
        outcome: "da_gui",
        status: "da_gui",
        rule_kind: match.groupKind,
        reason: "sent",
        match: match,
        retrieval: retrieval,
        confidence: retrieval.confidence,
        routed_category_id: retrieval.routed_category_id,
        routed_category_label: retrieval.routed_category_label,
        reply: replyText,
        draft: "",
      };
    }

    return {
      sent: false,
      skipped: false,
      outcome: "nhap_goi_y",
      status: "nhap_goi_y",
      rule_kind: match.groupKind,
      reason: "che_do_goi_y",
      match: match,
      retrieval: retrieval,
      confidence: retrieval.confidence,
      routed_category_id: retrieval.routed_category_id,
      routed_category_label: retrieval.routed_category_label,
      reply: replyText,
      draft: replyText,
    };
  }

  const LOG_OUTCOME_MAP = {
    da_gui: { label: "Đã gửi", cls: "ok" },
    da_goi_y: { label: "Nháp (gợi ý)", cls: "warn" },
    nhap_goi_y: { label: "Nháp (gợi ý)", cls: "warn" },
    bo_qua_khong_du_du_lieu: { label: "Nháp (thiếu dữ liệu)", cls: "warn" },
    nhap_khong_du_du_lieu: { label: "Nháp (thiếu dữ liệu)", cls: "warn" },
    bo_qua_cooldown: { label: "Bỏ qua (chờ cooldown)", cls: "muted" },
    cooldown: { label: "Bỏ qua (chờ cooldown)", cls: "muted" },
    bo_qua_vong_lap: { label: "Bỏ qua (tránh vòng lặp)", cls: "muted" },
    bo_qua_qua_tai: { label: "Bỏ qua (quá tải)", cls: "warn" },
    bo_qua_het_vong: { label: "Bỏ qua (hết vòng công cụ)", cls: "warn" },
    bo_qua: { label: "Bỏ qua", cls: "muted" },
    loi_ai: { label: "Lỗi AI", cls: "bad" },
    loi_mcp: { label: "Lỗi MCP", cls: "bad" },
    loi_gui: { label: "Lỗi gửi", cls: "bad" },
  };

  function formatLogOutcome(outcome, sentWaitingReply) {
    const key = String(outcome || "").trim();
    if (key === "bo_qua_khong_du_du_lieu" && sentWaitingReply === true) {
      return { label: "Đã gửi câu chờ (thiếu dữ liệu)", cls: "ok" };
    }
    if (key && hasOwn(LOG_OUTCOME_MAP, key)) {
      const hit = LOG_OUTCOME_MAP[key];
      return { label: hit.label, cls: hit.cls };
    }
    return { label: key || "Không rõ", cls: "muted" };
  }

  const REASON_LABELS = {
    nguon_can_p2b: "Nguồn dữ liệu này cần P2b (chưa truy hồi trực tiếp trong P2a) · nguon_can_p2b",
    het_vong_cong_cu: "AI vượt quá số vòng gọi công cụ MCP cho phép · het_vong_cong_cu",
    thieu_mcp_server: "Chưa chọn máy chủ MCP cho chế độ công cụ · thieu_mcp_server",
    cong_cu_chi_ho_tro_openai: "Chế độ công cụ MCP chỉ hỗ trợ nguồn OpenAI tương thích · cong_cu_chi_ho_tro_openai",
    mcp_khong_co_cong_cu: "Máy chủ MCP không trả về công cụ khả dụng · mcp_khong_co_cong_cu",
    kiem_can_cu_khong_dat: "Câu trả lời có nội dung ngoài tài liệu gắn — đã hạ sang gợi ý · kiem_can_cu_khong_dat",
    kiem_can_cu_loi: "Không kiểm được căn cứ (AI lỗi hoặc JSON hỏng) — đã hạ sang gợi ý · kiem_can_cu_loi",
    phai_chon_it_nhat_mot_nguon: "Phải bật ít nhất một nguồn (Kho dữ liệu KB hoặc Công cụ MCP) · phai_chon_it_nhat_mot_nguon",
  };

  function formatReasonLabel(reason) {
    const r = String(reason || "").trim();
    if (!r) return "";
    if (hasOwn(REASON_LABELS, r)) {
      return REASON_LABELS[r];
    }
    return r;
  }

  function slugifyMcpId(name) {
    const tokens = tokenizeFolded(foldText(name));
    if (tokens.length === 0) return "";
    return tokens.join("_").slice(0, 48);
  }

  function serializeMcpServersForPut(list) {
    const arr = Array.isArray(list) ? list : [];
    const out = [];
    for (let i = 0; i < arr.length; i++) {
      const s = arr[i];
      if (!s || !s.id) continue;
      const rawT = Number(s.timeout_s);
      const timeoutS = (s.timeout_s !== undefined && s.timeout_s !== null && s.timeout_s !== "" && Number.isFinite(rawT))
        ? Math.max(1, Math.min(60, Math.round(rawT)))
        : 15;
      const item = {
        id: String(s.id).trim(),
        name: String(s.name || s.id).trim(),
        url: String(s.url || "").trim(),
        allow_private: Boolean(s.allow_private),
        timeout_s: timeoutS,
      };
      if (s.auth_token && String(s.auth_token).trim()) {
        item.auth_token = String(s.auth_token).trim();
      }
      if (s.clear_auth === true) {
        item.clear_auth = true;
      }
      out.push(item);
    }
    return out;
  }

  function validateConnectorConfig(sourceType, cfg) {
    const st = normalizeSourceType(sourceType);
    const c = (cfg && typeof cfg === "object") ? cfg : {};
    if (st === "mcp") {
      if (!String(c.mcp_endpoint || "").trim()) {
        return "Vui lòng nhập endpoint / lệnh cho nguồn MCP.";
      }
      if (!String(c.mcp_target || "").trim()) {
        return "Vui lòng nhập resource URI hoặc tool name cho nguồn MCP.";
      }
    } else if (st === "drive") {
      if (!String(c.drive_folder_id || "").trim()) {
        return "Vui lòng nhập Google Drive Folder ID.";
      }
    } else if (st === "online") {
      if (!String(c.online_url || "").trim()) {
        return "Vui lòng nhập URL nguồn online.";
      }
      if (c.online_auth_type === "header" && !String(c.online_auth_header || "").trim()) {
        return "Vui lòng nhập tên HTTP header xác thực.";
      }
      const rt = String(c.online_refresh_time || "").trim();
      if (rt && !/^([01]\d|2[0-3]):[0-5]\d$/.test(rt)) {
        return "Giờ tự làm mới phải theo định dạng HH:MM (vd: 03:00).";
      }
    }
    return "";
  }

  function buildConnectorFields(ctx, opts) {
    const h = ctx.h;
    const o = (opts && typeof opts === "object") ? opts : {};
    const mode = o.mode === "edit" ? "edit" : "create";
    const sourceType = normalizeSourceType(o.sourceType);
    const hasAuth = Boolean(o.hasAuth);
    const authHint = String(o.authHint || "").trim();
    const isCreate = mode === "create";

    const rawCfg = (o.sourceConfig && typeof o.sourceConfig === "object") ? o.sourceConfig : {};
    const draft = {
      mcp_transport: rawCfg.mcp_transport === "stdio" ? "stdio" : "http",
      mcp_endpoint: String(rawCfg.mcp_endpoint || ""),
      mcp_target: String(rawCfg.mcp_target || ""),
      drive_folder_id: String(rawCfg.drive_folder_id || ""),
      drive_account_hint: String(rawCfg.drive_account_hint || ""),
      online_url: String(rawCfg.online_url || ""),
      online_auth_type: (rawCfg.online_auth_type === "bearer" || rawCfg.online_auth_type === "header" || rawCfg.online_auth_type === "basic")
        ? rawCfg.online_auth_type
        : "none",
      online_auth_header: String(rawCfg.online_auth_header || ""),
      online_refresh_time: String(rawCfg.online_refresh_time || ""),
    };
    let draftAuthToken = "";
    let draftClearAuth = false;

    const rootEl = o.containerEl || h("div", {
      id: isCreate ? "ai-kb-source-fields" : undefined,
      class: "ai-kb-source-fields",
    });

    const refs = Object.create(null);

    function syncDraftFromRefs() {
      if (refs.mcp_transport) draft.mcp_transport = refs.mcp_transport.value === "stdio" ? "stdio" : "http";
      if (refs.mcp_endpoint) draft.mcp_endpoint = String(refs.mcp_endpoint.value || "");
      if (refs.mcp_target) draft.mcp_target = String(refs.mcp_target.value || "");
      if (refs.drive_folder_id) draft.drive_folder_id = String(refs.drive_folder_id.value || "");
      if (refs.drive_account_hint) draft.drive_account_hint = String(refs.drive_account_hint.value || "");
      if (refs.online_url) draft.online_url = String(refs.online_url.value || "");
      if (refs.online_auth_type) draft.online_auth_type = String(refs.online_auth_type.value || "none");
      if (refs.online_auth_header) draft.online_auth_header = String(refs.online_auth_header.value || "");
      if (refs.online_refresh_time) draft.online_refresh_time = String(refs.online_refresh_time.value || "");
      if (refs.auth_token) draftAuthToken = String(refs.auth_token.value || "");
      if (refs.clear_auth) draftClearAuth = Boolean(refs.clear_auth.checked);
    }

    function clearRefs() {
      const ks = Object.keys(refs);
      for (let i = 0; i < ks.length; i++) delete refs[ks[i]];
    }

    function makeField(labelText, inputEl, inputId) {
      return h("div", { class: "field" },
        h("label", inputId ? { for: inputId } : {}, labelText),
        inputEl);
    }

    function render() {
      clearRefs();
      const nodes = [];

      if (sourceType === "upload") {
        nodes.push(h("p", { class: "inote" }, "Tải tệp .txt / .md lên sau khi tạo phạm trù."));
        putNodes(ctx, rootEl, nodes);
        return;
      }

      if (sourceType === "mcp") {
        const transportId = isCreate ? "ai-kb-mcp-transport" : undefined;
        const transportSel = h("select", {
          id: transportId,
          "data-kb-field": "mcp_transport",
          "aria-label": "Giao thức MCP",
          onchange: () => {
            syncDraftFromRefs();
            if (draft.mcp_transport !== "http") draftAuthToken = "";
            render();
          },
        },
        h("option", { value: "http", selected: draft.mcp_transport === "http" }, "http (HTTP/SSE)"),
        h("option", { value: "stdio", selected: draft.mcp_transport === "stdio" }, "stdio (Lệnh cục bộ)"));
        transportSel.value = draft.mcp_transport;
        refs.mcp_transport = transportSel;

        const endpointId = isCreate ? "ai-kb-mcp-endpoint" : undefined;
        const endpointIn = h("input", {
          id: endpointId,
          type: "text",
          "data-kb-field": "mcp_endpoint",
          value: draft.mcp_endpoint,
          placeholder: draft.mcp_transport === "stdio"
            ? "Lệnh thực thi (vd: npx hoặc mcp-server)"
            : "URL HTTP(S) (vd: https://mcp.example.com/mcp)",
        });
        endpointIn.value = draft.mcp_endpoint;
        refs.mcp_endpoint = endpointIn;

        const targetId = isCreate ? "ai-kb-mcp-target" : undefined;
        const targetIn = h("input", {
          id: targetId,
          type: "text",
          "data-kb-field": "mcp_target",
          value: draft.mcp_target,
          placeholder: "Resource URI hoặc tool name (vd: kb://pricing)",
        });
        targetIn.value = draft.mcp_target;
        refs.mcp_target = targetIn;

        nodes.push(
          makeField("Transport MCP", transportSel, transportId),
          makeField("Endpoint / Lệnh MCP *", endpointIn, endpointId),
          makeField("Resource URI / Tool name *", targetIn, targetId)
        );

        if (draft.mcp_transport === "http") {
          const authId = isCreate ? "ai-kb-source-auth" : undefined;
          const authIn = h("input", {
            id: authId,
            type: "password",
            "data-kb-field": "auth_token",
            value: draftAuthToken,
            placeholder: hasAuth
              ? ("Đã lưu (" + (authHint || "…") + ") — nhập để thay thế")
              : "Bearer token tuỳ chọn",
          });
          authIn.value = draftAuthToken;
          refs.auth_token = authIn;
          nodes.push(makeField("Bearer token (tuỳ chọn)", authIn, authId));
        }
      } else if (sourceType === "drive") {
        const folderId = isCreate ? "ai-kb-drive-folder" : undefined;
        const folderIn = h("input", {
          id: folderId,
          type: "text",
          "data-kb-field": "drive_folder_id",
          value: draft.drive_folder_id,
          placeholder: "Google Drive Folder ID (vd: 1AbCdEf...)",
        });
        folderIn.value = draft.drive_folder_id;
        refs.drive_folder_id = folderIn;

        const accId = isCreate ? "ai-kb-drive-account" : undefined;
        const accIn = h("input", {
          id: accId,
          type: "text",
          "data-kb-field": "drive_account_hint",
          value: draft.drive_account_hint,
          placeholder: "Email / nhãn tài khoản Drive tuỳ chọn",
        });
        accIn.value = draft.drive_account_hint;
        refs.drive_account_hint = accIn;

        nodes.push(
          makeField("Google Drive Folder ID *", folderIn, folderId),
          makeField("Email / nhãn tài khoản (tuỳ chọn)", accIn, accId)
        );
      } else if (sourceType === "online") {
        const urlId = isCreate ? "ai-kb-online-url" : undefined;
        const urlIn = h("input", {
          id: urlId,
          type: "text",
          "data-kb-field": "online_url",
          value: draft.online_url,
          placeholder: "https://example.com/kb/",
        });
        urlIn.value = draft.online_url;
        refs.online_url = urlIn;

        const authTypeId = isCreate ? "ai-kb-online-auth-type" : undefined;
        const authTypeSel = h("select", {
          id: authTypeId,
          "data-kb-field": "online_auth_type",
          "aria-label": "Kiểu xác thực kho online",
          onchange: () => {
            syncDraftFromRefs();
            if (draft.online_auth_type === "none") draftAuthToken = "";
            render();
          },
        },
        h("option", { value: "none", selected: draft.online_auth_type === "none" }, "none (Không xác thực)"),
        h("option", { value: "bearer", selected: draft.online_auth_type === "bearer" }, "bearer (Bearer token)"),
        h("option", { value: "header", selected: draft.online_auth_type === "header" }, "header (Header tuỳ chỉnh)"),
        h("option", { value: "basic", selected: draft.online_auth_type === "basic" }, "basic (Basic auth)"));
        authTypeSel.value = draft.online_auth_type;
        refs.online_auth_type = authTypeSel;

        nodes.push(
          makeField("URL nguồn online *", urlIn, urlId),
          makeField("Kiểu xác thực", authTypeSel, authTypeId)
        );

        if (draft.online_auth_type === "header") {
          const headerId = isCreate ? "ai-kb-online-auth-header" : undefined;
          const headerIn = h("input", {
            id: headerId,
            type: "text",
            "data-kb-field": "online_auth_header",
            value: draft.online_auth_header,
            placeholder: "Tên HTTP header (vd: X-API-Key)",
          });
          headerIn.value = draft.online_auth_header;
          refs.online_auth_header = headerIn;
          nodes.push(makeField("Tên HTTP header *", headerIn, headerId));
        }

        if (draft.online_auth_type !== "none") {
          const authId = isCreate ? "ai-kb-source-auth" : undefined;
          const authIn = h("input", {
            id: authId,
            type: "password",
            "data-kb-field": "auth_token",
            value: draftAuthToken,
            placeholder: hasAuth
              ? ("Đã lưu (" + (authHint || "…") + ") — nhập để thay thế")
              : "Token / secret xác thực",
          });
          authIn.value = draftAuthToken;
          refs.auth_token = authIn;
          nodes.push(makeField("Token / Secret", authIn, authId));
        }

        const refreshId = isCreate ? "ai-kb-online-refresh-time" : undefined;
        const refreshIn = h("input", {
          id: refreshId,
          type: "text",
          "data-kb-field": "online_refresh_time",
          value: draft.online_refresh_time,
          placeholder: "03:00",
        });
        refreshIn.value = draft.online_refresh_time;
        refs.online_refresh_time = refreshIn;
        nodes.push(makeField("Giờ tự làm mới mỗi 24 giờ (HH:MM)", refreshIn, refreshId));
      }

      if (!isCreate && hasAuth && (sourceType === "mcp" || sourceType === "online")) {
        const clearCb = h("input", {
          type: "checkbox",
          "data-kb-field": "clear_auth",
          checked: draftClearAuth,
        });
        clearCb.checked = draftClearAuth;
        refs.clear_auth = clearCb;
        nodes.push(h("label", { class: "ai-ar-toggle-row" }, clearCb, h("span", {}, "Xoá khoá/token đã lưu")));
      }

      putNodes(ctx, rootEl, nodes);
    }

    render();

    return {
      el: rootEl,
      getValues: function () {
        syncDraftFromRefs();
        const cfg = {};
        if (sourceType === "mcp") {
          cfg.mcp_transport = draft.mcp_transport === "stdio" ? "stdio" : "http";
          cfg.mcp_endpoint = draft.mcp_endpoint.trim();
          cfg.mcp_target = draft.mcp_target.trim();
        } else if (sourceType === "drive") {
          cfg.drive_folder_id = draft.drive_folder_id.trim();
          cfg.drive_account_hint = draft.drive_account_hint.trim();
        } else if (sourceType === "online") {
          cfg.online_url = draft.online_url.trim();
          cfg.online_auth_type = draft.online_auth_type || "none";
          if (cfg.online_auth_type === "header") {
            cfg.online_auth_header = draft.online_auth_header.trim();
          }
          const refreshTime = draft.online_refresh_time.trim();
          if (refreshTime) {
            cfg.online_refresh_time = refreshTime;
          }
        }
        return {
          source_type: sourceType,
          source_config: cfg,
          auth_token: draftAuthToken.trim(),
          clear_auth: draftClearAuth,
        };
      },
    };
  }

  function formatBytes(bytes) {
    const n = Number(bytes || 0);
    if (!Number.isFinite(n) || n <= 0) return "0 B";
    if (n < 1024) return Math.round(n) + " B";
    return (n / 1024).toFixed(1) + " KB";
  }

  function formatLogTime(ts) {
    if (ts == null || ts === "") return "—";
    let d;
    if (typeof ts === "number") {
      d = new Date(ts > 1e12 ? ts : ts * 1000);
    } else {
      d = new Date(String(ts));
    }
    if (!d || Number.isNaN(d.getTime())) return String(ts);
    const pad = (n) => (n < 10 ? "0" + n : String(n));
    return pad(d.getHours()) + ":" + pad(d.getMinutes()) + ":" + pad(d.getSeconds()) +
      " " + pad(d.getDate()) + "/" + pad(d.getMonth() + 1);
  }

  function formatShortDate(ts) {
    if (ts === null || ts === undefined || ts === "") return "";
    const n = Number(ts);
    if (!Number.isFinite(n) || n <= 0) return "";
    const d = new Date(n > 1e12 ? n : n * 1000);
    if (Number.isNaN(d.getTime())) return "";
    const pad = (x) => (x < 10 ? "0" + x : String(x));
    return pad(d.getDate()) + "/" + pad(d.getMonth() + 1) + "/" + d.getFullYear();
  }

  function readFileAsText(file) {
    if (file && typeof file.text === "function") {
      return file.text();
    }
    if (typeof FileReader !== "undefined") {
      return new Promise((resolve, reject) => {
        const reader = new FileReader();
        reader.onload = () => resolve(String(reader.result || ""));
        reader.onerror = () => reject(new Error("Không đọc được tệp"));
        reader.readAsText(file);
      });
    }
    return Promise.reject(new Error("Trình duyệt không hỗ trợ đọc tệp"));
  }

  async function renderAutoReplyPanel(ctx, opts) {
    const h = ctx.h;
    const o = (opts && typeof opts === "object") ? opts : {};
    const targetEl = o.targetEl;
    const hasProvidedSources = Array.isArray(o.sources);
    let sources = hasProvidedSources ? o.sources : [];
    const runConfirm = typeof o.runWithRequiredConfirm === "function"
      ? o.runWithRequiredConfirm
      : ((path, method, body) => {
          if (typeof body === "function") {
            const built = body("");
            if (typeof FormData !== "undefined" && built instanceof FormData && typeof ctx.apiForm === "function") {
              return ctx.apiForm(path, built);
            }
            return ctx.api(path, method, built);
          }
          return ctx.api(path, method, body);
        });

    if (!targetEl) return null;
    if (typeof targetEl._aiKbOnlinePollStop === "function") {
      targetEl._aiKbOnlinePollStop();
    }
    putNodes(ctx, targetEl, h("p", { class: "inote" }, "Đang tải cấu hình tự trả lời…"));

    const state = {
      config: normalizeConfig({}),
      categories: [],
      docsByCat: Object.create(null),
      logs: [],
      logsError: "",
    };
    let uploadBusy = false;

    async function fetchCategoryDocs(catId, fallbackCat) {
      const st = fallbackCat ? normalizeSourceType(fallbackCat.source_type) : "upload";
      if (st !== "upload" && st !== "online") {
        return [];
      }
      const qs = st === "online" ? "?preview=1&limit=3" : "";
      try {
        const res = await ctx.api("/api/ai/kb/categories/" + encodeURIComponent(catId) + "/docs" + qs);
        if (res && Array.isArray(res.docs)) return res.docs;
        return st === "upload" && fallbackCat && Array.isArray(fallbackCat.docs) ? fallbackCat.docs : [];
      } catch (_e) {
        return st === "upload" && fallbackCat && Array.isArray(fallbackCat.docs) ? fallbackCat.docs : [];
      }
    }

    async function loadDocsForCategory(catId, fallbackCat) {
      state.docsByCat[catId] = await fetchCategoryDocs(catId, fallbackCat);
    }

    async function reloadCategoriesAndDocs() {
      const catRes = await ctx.api("/api/ai/kb/categories");
      if (!catRes || catRes.error) {
        throw new Error(String((catRes && catRes.error) || "Không tải lại được danh mục kho dữ liệu"));
      }
      state.categories = Array.isArray(catRes.categories) ? catRes.categories : [];
      const nextDocs = Object.create(null);
      await Promise.all(state.categories.map(async (cat) => {
        if (!cat || !cat.id) return;
        nextDocs[cat.id] = await fetchCategoryDocs(cat.id, cat);
      }));
      state.docsByCat = nextDocs;
    }

    async function reloadLogs() {
      const logRes = await ctx.api("/api/ai/autoreply/logs?limit=50");
      if (!logRes || logRes.error) {
        throw new Error(String((logRes && logRes.error) || "Không tải được nhật ký"));
      }
      state.logsError = "";
      state.logs = Array.isArray(logRes.logs) ? logRes.logs : [];
    }

    try {
      const logPromise = Promise.resolve()
        .then(() => ctx.api("/api/ai/autoreply/logs?limit=50"))
        .catch((err) => ({
          error: String((err && err.message) || err || "Không tải được nhật ký"),
        }));
      const shouldFetchSources = !hasProvidedSources && (o.sources === undefined || o.sources === null);
      const sourcesPromise = shouldFetchSources
        ? Promise.resolve()
            .then(() => ctx.api("/api/ai/sources"))
            .catch(() => null)
        : Promise.resolve(null);
      const results = await Promise.all([
        ctx.api("/api/ai/autoreply"),
        ctx.api("/api/ai/kb/categories"),
        logPromise,
        sourcesPromise,
      ]);
      const arRes = results[0];
      const catRes = results[1];
      const logRes = results[2];
      const srcRes = results[3];
      if (shouldFetchSources && srcRes) {
        if (Array.isArray(srcRes)) {
          sources = srcRes;
        } else if (Array.isArray(srcRes.sources)) {
          sources = srcRes.sources;
        } else if (Array.isArray(srcRes.items)) {
          sources = srcRes.items;
        } else {
          sources = [];
        }
      }

      if (!arRes || arRes.error) {
        throw new Error(String((arRes && arRes.error) || "Không tải được cấu hình tự trả lời"));
      }
      if (!catRes || catRes.error) {
        throw new Error(String((catRes && catRes.error) || "Không tải được danh mục kho dữ liệu"));
      }
      state.config = normalizeConfig(arRes);
      state.categories = Array.isArray(catRes.categories) ? catRes.categories : [];
      if (!logRes || logRes.error) {
        state.logsError = String((logRes && logRes.error) || "Không tải được nhật ký tự trả lời");
        state.logs = [];
      } else {
        state.logsError = "";
        state.logs = Array.isArray(logRes.logs) ? logRes.logs : [];
      }

      await Promise.all(state.categories.map((cat) => (cat && cat.id ? loadDocsForCategory(cat.id, cat) : Promise.resolve())));
    } catch (e) {
      const msg = String((e && e.message) || e || "Lỗi không rõ");
      const retryBtn = h("button", {
        id: "ai-ar-retry-btn",
        type: "button",
        class: "btn sm",
        onclick: () => {
          renderAutoReplyPanel(ctx, opts).catch(() => {});
        },
      }, "Thử lại");
      putNodes(ctx, targetEl,
        h("div", { class: "notice bad ai-ar-load-err" },
          h("p", {}, "Không tải được cấu hình tự trả lời: " + msg),
          retryBtn));
      throw e;
    }

    // ---- Section 1: Công tắc tổng & an toàn ----
    const masterToggle = h("input", { id: "ai-ar-master-toggle", type: "checkbox" });
    masterToggle.checked = Boolean(state.config.bat_tong);

    const cooldownInput = h("input", {
      id: "ai-ar-cooldown",
      type: "number",
      min: "0",
      max: String(MAX_COOLDOWN_S),
      value: String(state.config.cooldown_s),
    });
    cooldownInput.value = String(state.config.cooldown_s);

    const minConfInput = h("input", {
      id: "ai-ar-min-conf",
      type: "number",
      step: "0.05",
      min: "0.15",
      max: "0.95",
      value: String(state.config.min_confidence),
    });
    minConfInput.value = String(state.config.min_confidence);

    const saveCfgBtn = h("button", { id: "ai-ar-save-btn", type: "button", class: "btn sm primary", title: "Lưu cấu hình tự trả lời" }, "Lưu");

    // Cấu hình tự trả lời chỉ lên máy chủ khi bấm Lưu (có bước xác nhận mật khẩu/PIN bắt buộc),
    // nên mọi thay đổi trong ma trận chỉ nằm trong trang cho tới lúc đó: hiện thanh "chưa lưu" dính cuối màn.
    let cfgDirty = false;
    const unsavedSaveBtn = h("button", { id: "ai-ar-unsaved-save-btn", type: "button", class: "btn primary sm" }, "Lưu cấu hình tự trả lời");
    const unsavedBar = h("div", { id: "ai-ar-unsaved-bar", class: "ai-ar-unsaved-bar", role: "status", hidden: true },
      h("span", { class: "ai-ar-unsaved-text" }, "Có thay đổi chưa lưu — chưa có hiệu lực cho tới khi bấm Lưu."),
      unsavedSaveBtn);
    function setCfgDirty(v) {
      cfgDirty = !!v;
      unsavedBar.hidden = !cfgDirty;
    }
    function markCfgDirty() {
      setCfgDirty(true);
    }
    unsavedSaveBtn.addEventListener("click", () => saveCfgBtn.click());
    // Nút Lưu ngay trong từng khung (người lạ, danh bạ, từng người/nhóm). Máy chủ lưu cấu hình tự trả lời
    // thành MỘT tài liệu nên mọi nút Lưu cùng lưu toàn bộ thay đổi chưa lưu trên trang.
    function makeCardSaveBtn() {
      return h("button", {
        type: "button",
        class: "btn sm primary ai-ar-card-save",
        title: "Lưu cấu hình tự trả lời (gồm mọi thay đổi chưa lưu trên trang này)",
        onclick: () => saveCfgBtn.click(),
      }, "Lưu");
    }
    if (typeof window !== "undefined" && typeof window.addEventListener === "function") {
      window.__raArIsDirty = () => cfgDirty && targetEl.isConnected;
      if (!window.__raArUnloadBound) {
        window.__raArUnloadBound = true;
        window.addEventListener("beforeunload", (ev) => {
          if (typeof window.__raArIsDirty === "function" && window.__raArIsDirty()) {
            ev.preventDefault();
            ev.returnValue = "";
          }
        });
      }
    }

    // Keep controls mounted when folding a row so unsaved values and rowRefs survive.
    const expandedRows = new Set();
    function compactRow(root, key, title, subtitle, status, summary, watchEls) {
      if (key === "dryrun" || key === "logs") {
        const heading = root.querySelector("h3");
        if (heading) heading.remove();
        root.classList.remove("card");
      }
      const detail = h("div", { class: "ai-src-detail", hidden: !expandedRows.has(key) });
      Array.from(root.childNodes).forEach((node) => detail.appendChild(node));
      const nameEl = typeof title === "string" ? h("span", { class: "ai-src-row-name" }, title) : title;
      const summaryEl = h("span", { class: "ai-src-row-model" });
      const statusEl = h("span", { class: "pill" });
      const rowBtn = h("button", {
        type: "button", class: "ai-src-row",
        "aria-expanded": expandedRows.has(key) ? "true" : "false",
        onclick: () => {
          const open = detail.hidden;
          detail.hidden = !open;
          rowBtn.setAttribute("aria-expanded", open ? "true" : "false");
          root.classList.toggle("is-expanded", open);
          if (open) expandedRows.add(key); else expandedRows.delete(key);
        },
      }, nameEl, subtitle ? h("span", { class: "ai-src-row-type" }, subtitle) : null, summaryEl, statusEl);
      function refreshSummary() {
        summaryEl.textContent = summary ? summary() : "Bấm để xem chi tiết";
        statusEl.textContent = status ? status() : "Chi tiết";
      }
      detail.addEventListener("change", refreshSummary);
      if (Array.isArray(watchEls)) {
        for (let i = 0; i < watchEls.length; i++) {
          const el = watchEls[i];
          if (el && typeof el.addEventListener === "function") {
            el.addEventListener("change", refreshSummary);
          }
        }
      }
      refreshSummary();
      root.classList.add("ai-src-row-card");
      root.classList.toggle("is-expanded", expandedRows.has(key));
      root.appendChild(rowBtn);
      root.appendChild(detail);
      return root;
    }
    function compactRule(root, key, title, subtitle, ref) {
      return compactRow(root, key, title, subtitle,
        () => ref.batCb.checked ? "Đang bật" : "Đang tắt",
        () => {
          const id = String(ref.sourceSel.value || "");
          const src = sources.find((s) => s.id === id);
          let sourceName = "AI mặc định";
          if (id) sourceName = src ? (src.name || id) : "Thiếu nguồn: " + id;
          const useKb = Boolean(ref.dungKbCb && ref.dungKbCb.checked);
          const useMcp = Boolean(ref.dungCongCuCb && ref.dungCongCuCb.checked);
          let modeLabel = "Chưa chọn nguồn";
          if (ref.chiNoiDungCb && ref.chiNoiDungCb.checked) {
            modeLabel = "Chỉ nội dung gắn";
          } else if (useKb && useMcp) {
            modeLabel = "KB + Công cụ MCP";
          } else if (useMcp) {
            modeLabel = "Công cụ MCP";
          } else if (useKb) {
            modeLabel = "Kho dữ liệu";
          }
          return sourceName
            + " · " + modeLabel
            + " · " + (ref.modeSel.value === "goi_y" ? "Gợi ý" : "Tự gửi");
        },
        [ref.batCb, ref.sourceSel, ref.modeSel, ref.chiNoiDungCb, ref.dungKbCb, ref.dungCongCuCb]);
    }

    const section1 = makeSection(ctx, "ai-ar-overview", "Công tắc tổng & an toàn",
      h("div", { class: "ai-src-toolbar" },
        h("label", { class: "ai-ar-toggle-row", for: "ai-ar-master-toggle" }, masterToggle, h("span", {}, "Bật AI tự trả lời")),
        h("div", { class: "field field-row" }, h("label", { for: "ai-ar-cooldown" }, "Chờ (giây)"), cooldownInput),
        h("div", { class: "field field-row" }, h("label", { for: "ai-ar-min-conf" }, "Ngưỡng nối đất"), minConfInput),
        saveCfgBtn),
      h("p", { class: "inote" }, "Mặc định: tự gửi khi cổng nối đất đạt; thiếu dữ liệu thì giữ nháp."));

    // ---- Section 2: Ma trận cấu hình theo nhóm ----
    const matrixWrap = h("div", { id: "ai-ar-matrix", class: "ai-src-list" });
    // Mọi ô nhập/chọn trong ma trận (trừ ô tìm danh bạ) đều là thay đổi cần lưu.
    ["change", "input"].forEach((evName) => {
      matrixWrap.addEventListener(evName, (ev) => {
        const t = ev && ev.target;
        if (t && t.classList && t.classList.contains("ai-ar-picker-search")) return;
        markCfgDirty();
      });
    });
    [masterToggle, cooldownInput, minConfInput].forEach((el) => {
      el.addEventListener("change", markCfgDirty);
      el.addEventListener("input", markCfgDirty);
    });
    const missingSummaryEl = h("div", {
      class: "notice bad ai-ar-missing-summary",
      role: "alert",
      hidden: true,
    });
    missingSummaryEl.hidden = true;
    const rowRefs = {
      nguoi_la: null,
      danh_ba: null,
      nguoi_cu_the: [],
      nhom: [],
    };
    const contactsState = {
      accountUid: (ctx && ctx.S && ctx.S.uid) ? String(ctx.S.uid).trim() : "",
      loaded: false,
      loading: false,
      error: "",
      friends: [],
      groups: [],
      conversationsChecked: false,
      seq: 0,
    };
    const pickerState = {
      nguoi_cu_the: { open: false, query: "", replaceIdx: -1 },
      nhom: { open: false, query: "", replaceIdx: -1 },
    };
    const pickerRefs = { nguoi_cu_the: null, nhom: null };

    function closeAllPickers() {
      pickerState.nguoi_cu_the.open = false;
      pickerState.nguoi_cu_the.query = "";
      pickerState.nguoi_cu_the.replaceIdx = -1;
      pickerState.nhom.open = false;
      pickerState.nhom.query = "";
      pickerState.nhom.replaceIdx = -1;
    }

    function isMissingSourceId(srcId) {
      const id = String(srcId || "").trim();
      if (!id) return false;
      for (let i = 0; i < sources.length; i++) {
        const s = sources[i];
        if (s && String(s.id || "").trim() === id) return false;
      }
      return true;
    }

    function updateMissingSummary() {
      const missingItems = [];
      const fixedSpecs = [
        { key: "nguoi_la", label: "Người lạ" },
        { key: "danh_ba", label: "Danh bạ" },
      ];
      for (let i = 0; i < fixedSpecs.length; i++) {
        const spec = fixedSpecs[i];
        const ref = rowRefs[spec.key];
        const srcId = ref && ref.sourceSel ? String(ref.sourceSel.value || "").trim() : "";
        if (isMissingSourceId(srcId)) {
          missingItems.push(spec.label + " (" + srcId + ")");
        }
      }
      const listSpecs = [
        { key: "nguoi_cu_the", label: "Người cụ thể" },
        { key: "nhom", label: "Nhóm cụ thể" },
      ];
      for (let j = 0; j < listSpecs.length; j++) {
        const lspec = listSpecs[j];
        const arr = Array.isArray(rowRefs[lspec.key]) ? rowRefs[lspec.key] : [];
        for (let k = 0; k < arr.length; k++) {
          const ref = arr[k];
          const srcId = ref && ref.sourceSel ? String(ref.sourceSel.value || "").trim() : "";
          if (isMissingSourceId(srcId)) {
            const targetName = String((ref.label || ref.id) || ("#" + (k + 1))).trim();
            missingItems.push(lspec.label + " \"" + targetName + "\" (" + srcId + ")");
          }
        }
      }

      if (missingItems.length === 0) {
        missingSummaryEl.hidden = true;
        putNodes(ctx, missingSummaryEl);
        return;
      }
      missingSummaryEl.hidden = false;
      putNodes(ctx, missingSummaryEl,
        h("strong", {}, "Cảnh báo nguồn AI không tồn tại: "),
        "Có " + missingItems.length + " quy tắc đang trỏ tới nguồn AI đã bị xoá: " + missingItems.join(", ") + ". Vui lòng chọn nguồn hợp lệ rồi lưu cấu hình.");
    }

    function attachSourceWarning(sourceSel) {
      const warnEl = h("div", {
        class: "notice bad ai-ar-missing-src-warn",
        role: "alert",
        hidden: true,
      });
      warnEl.hidden = true;

      function syncWarn() {
        const curSrcId = String(sourceSel.value || "").trim();
        if (isMissingSourceId(curSrcId)) {
          warnEl.hidden = false;
          putNodes(ctx, warnEl,
            "Nguồn AI \"" + curSrcId + "\" đã bị xoá hoặc không còn tồn tại. Vui lòng chọn nguồn khác hoặc \"-- Dùng AI mặc định --\".");
        } else {
          warnEl.hidden = true;
          putNodes(ctx, warnEl);
        }
      }

      syncWarn();
      sourceSel.addEventListener("change", () => {
        syncWarn();
        updateMissingSummary();
      });
      return warnEl;
    }

    function buildSourceSelect(selectedSourceId) {
      const targetId = String(selectedSourceId || "").trim();
      const optEls = [h("option", { value: "", selected: targetId === "" }, "-- Dùng AI mặc định --")];
      const seen = Object.create(null);
      for (let i = 0; i < sources.length; i++) {
        const s = sources[i];
        const sId = (s && s.id != null) ? String(s.id).trim() : "";
        if (!sId || seen[sId]) continue;
        seen[sId] = true;
        const label = String((s.name && String(s.name).trim()) || (s.label && String(s.label).trim()) || sId);
        optEls.push(h("option", { value: sId, selected: sId === targetId }, label));
      }
      if (targetId && !seen[targetId]) {
        optEls.push(h("option", {
          value: targetId,
          selected: true,
          "data-missing-source": "1",
        }, targetId + " (đã bị xoá / không tồn tại)"));
      }
      const sel = h("select", { "data-ar-field": "ai_source_id", "aria-label": "Nguồn AI" }, optEls);
      sel.value = targetId;
      return sel;
    }

    function buildModeSelect(cheDo) {
      const val = cheDo === "goi_y" ? "goi_y" : "tu_gui";
      const sel = h("select", { "data-ar-field": "che_do", "aria-label": "Chế độ trả lời" },
        h("option", { value: "tu_gui", selected: val === "tu_gui" }, "Tự gửi (khi đạt nối đất)"),
        h("option", { value: "goi_y", selected: val === "goi_y" }, "Chỉ gợi ý (nháp)"));
      sel.value = val;
      return sel;
    }

    function buildSourceModeCheckboxes(dungKb, dungCongCu) {
      const kbCb = h("input", { type: "checkbox", "data-ar-field": "dung_kb" });
      kbCb.checked = Boolean(dungKb);
      const mcpCb = h("input", { type: "checkbox", "data-ar-field": "dung_cong_cu" });
      mcpCb.checked = Boolean(dungCongCu);
      const errEl = h("p", { class: "inote ai-ar-source-mode-err", role: "alert", hidden: true },
        "Phải chọn ít nhất một nguồn (Kho dữ liệu KB hoặc Công cụ MCP).");
      errEl.hidden = true;
      const el = h("div", { class: "ai-ar-source-mode-wrap" },
        h("div", { class: "ai-ar-source-mode-list" },
          h("label", { class: "ai-ar-toggle-row" }, kbCb, h("span", {}, "Kho dữ liệu (KB nối đất)")),
          h("label", { class: "ai-ar-toggle-row" }, mcpCb, h("span", {}, "Công cụ (MCP)"))),
        errEl);
      return { el: el, kbCb: kbCb, mcpCb: mcpCb, errEl: errEl };
    }

    function wireSourceModeControls(sourceModeUi, sourceModeField, strictUi, scopeWrap, mcpWrap, mcpUi) {
      function syncModeVisibility() {
        const strictOnly = Boolean(strictUi.cb.checked);
        if (strictOnly) {
          sourceModeUi.kbCb.checked = true;
          sourceModeUi.mcpCb.checked = false;
          sourceModeUi.errEl.hidden = true;
        }
        sourceModeUi.kbCb.disabled = strictOnly;
        sourceModeUi.mcpCb.disabled = strictOnly;
        sourceModeField.classList.toggle("is-disabled", strictOnly);
        mcpWrap.classList.toggle("is-disabled", strictOnly);
        for (let i = 0; i < mcpUi.checkboxes.length; i++) {
          mcpUi.checkboxes[i].disabled = strictOnly;
        }
        const useKb = strictOnly || Boolean(sourceModeUi.kbCb.checked);
        const useTools = !strictOnly && Boolean(sourceModeUi.mcpCb.checked);
        scopeWrap.hidden = !useKb;
        mcpWrap.hidden = strictOnly || !useTools;
      }

      function handleSourceToggle(changedCb) {
        if (!strictUi.cb.checked && !sourceModeUi.kbCb.checked && !sourceModeUi.mcpCb.checked) {
          changedCb.checked = true;
          sourceModeUi.errEl.hidden = false;
          if (ctx.toast) ctx.toast("Phải bật ít nhất một nguồn (Kho dữ liệu KB hoặc Công cụ MCP).", 3500);
        } else {
          sourceModeUi.errEl.hidden = true;
        }
        syncModeVisibility();
      }

      syncModeVisibility();
      sourceModeUi.kbCb.addEventListener("change", () => handleSourceToggle(sourceModeUi.kbCb));
      sourceModeUi.mcpCb.addEventListener("change", () => handleSourceToggle(sourceModeUi.mcpCb));
      strictUi.cb.addEventListener("change", syncModeVisibility);
    }

    function buildStrictContentToggle(chiNoiDung) {
      const cb = h("input", { type: "checkbox", "data-ar-field": "chi_noi_dung" });
      cb.checked = Boolean(chiNoiDung);
      const el = h("div", { class: "ai-ar-strict-wrap" },
        h("label", { class: "ai-ar-toggle-row" }, cb, h("span", {}, "Chỉ nội dung gắn")),
        h("p", { class: "inote ai-ar-strict-note" },
          "Chỉ trả lời đúng nội dung trong kho dữ liệu gắn, tắt công cụ/MCP và kiểm căn cứ trước khi gửi (không chắc sẽ hạ sang gợi ý)."));
      return { el: el, cb: cb };
    }

    function buildMcpCheckboxes(selectedIds) {
      const servers = Array.isArray(state.config.mcp_servers) ? state.config.mcp_servers : [];
      if (servers.length === 0) {
        return {
          el: h("p", { class: "inote ai-ar-mcp-empty" }, "Chưa có máy chủ MCP — thêm ở mục Máy chủ công cụ (MCP) phía trên."),
          checkboxes: [],
        };
      }
      const selectedMap = Object.create(null);
      for (let i = 0; i < selectedIds.length; i++) selectedMap[selectedIds[i]] = true;

      const checkboxes = [];
      const chips = servers.map((srv) => {
        const cb = h("input", {
          type: "checkbox",
          value: srv.id,
          "data-mcp-server": srv.id,
        });
        cb.checked = Boolean(hasOwn(selectedMap, srv.id));
        checkboxes.push(cb);
        return h("label", { class: "ai-ar-scope-chip" },
          cb,
          h("span", {}, srv.name || srv.id),
          h("span", { class: "pill muted" }, srv.id));
      });
      return { el: h("div", { class: "ai-ar-scope-list" }, chips), checkboxes: checkboxes };
    }

    function buildScopeCheckboxes(groupKind, selectedIds) {
      const eligible = filterScopesForGroup(state.categories, groupKind);
      if (eligible.length === 0) {
        const msg = groupKind === "nguoi_la"
          ? "Chưa có phạm trù công khai — tạo ở Kho dữ liệu bên dưới."
          : "Chưa có phạm trù nào — tạo ở Kho dữ liệu bên dưới.";
        return { el: h("p", { class: "inote ai-ar-scope-empty" }, msg), checkboxes: [] };
      }
      const selectedMap = Object.create(null);
      for (let i = 0; i < selectedIds.length; i++) selectedMap[selectedIds[i]] = true;

      const checkboxes = [];
      const chips = eligible.map((cat) => {
        const cb = h("input", {
          type: "checkbox",
          value: cat.id,
          "data-scope-cat": cat.id,
        });
        cb.checked = Boolean(hasOwn(selectedMap, cat.id));
        checkboxes.push(cb);
        return h("label", { class: "ai-ar-scope-chip" },
          cb,
          h("span", {}, cat.label || cat.name || cat.id),
          cat.cong_khai ? h("span", { class: "pill ok" }, "Công khai") : h("span", { class: "pill" }, "Nội bộ"));
      });
      return { el: h("div", { class: "ai-ar-scope-list" }, chips), checkboxes: checkboxes };
    }

    function readRowRef(ref, isSpecific) {
      const dataScope = [];
      for (let i = 0; i < ref.scopeCheckboxes.length; i++) {
        const cb = ref.scopeCheckboxes[i];
        if (cb.checked) dataScope.push(String(cb.value || cb.getAttribute("data-scope-cat") || ""));
      }
      const mcpServerIds = [];
      if (Array.isArray(ref.mcpCheckboxes)) {
        for (let i = 0; i < ref.mcpCheckboxes.length; i++) {
          const cb = ref.mcpCheckboxes[i];
          if (cb.checked) mcpServerIds.push(String(cb.value || cb.getAttribute("data-mcp-server") || ""));
        }
      }
      const chiNoiDung = Boolean(ref.chiNoiDungCb && ref.chiNoiDungCb.checked);
      const rawKb = Boolean(ref.dungKbCb && ref.dungKbCb.checked);
      const rawMcp = Boolean(ref.dungCongCuCb && ref.dungCongCuCb.checked);
      const base = {
        bat: Boolean(ref.batCb.checked),
        ai_source_id: String(ref.sourceSel.value || "").trim(),
        che_do: ref.modeSel.value === "goi_y" ? "goi_y" : "tu_gui",
        data_scope: normalizeScopeList(dataScope),
        chi_noi_dung: chiNoiDung,
        dung_kb: chiNoiDung ? (rawKb || rawMcp) : rawKb,
        dung_cong_cu: chiNoiDung ? false : rawMcp,
        dung_cong_cu_kb: ref.dung_cong_cu_kb === undefined ? true : Boolean(ref.dung_cong_cu_kb),
        mcp_server_ids: normalizeScopeList(mcpServerIds),
      };
      if (!isSpecific) return base;
      const label = String(ref.label || "").trim();
      return Object.assign({
        id: String(ref.id || "").trim(),
        label: label,
        ten: label,
      }, base);
    }

    function syncMatrixDraftToState() {
      if (rowRefs.nguoi_la) state.config.nguoi_la = readRowRef(rowRefs.nguoi_la, false);
      if (rowRefs.danh_ba) state.config.danh_ba = readRowRef(rowRefs.danh_ba, false);
      if (rowRefs.nguoi_cu_the.length || state.config.nguoi_cu_the.length) {
        state.config.nguoi_cu_the = rowRefs.nguoi_cu_the.map((r) => readRowRef(r, true));
      }
      if (rowRefs.nhom.length || state.config.nhom.length) {
        state.config.nhom = rowRefs.nhom.map((r) => readRowRef(r, true));
      }
    }

    function createFixedGroupRow(groupKind, title, rule) {
      const batCb = h("input", { type: "checkbox", "data-ar-field": "bat" });
      batCb.checked = Boolean(rule.bat);
      const sourceSel = buildSourceSelect(rule.ai_source_id);
      const missingSrcWarn = attachSourceWarning(sourceSel);
      const modeSel = buildModeSelect(rule.che_do);
      const sourceModeUi = buildSourceModeCheckboxes(rule.dung_kb, rule.dung_cong_cu);
      const sourceModeField = h("div", { class: "field ai-ar-source-mode-field", role: "group", "aria-label": "Chế độ nguồn" },
        h("span", { class: "ai-ar-sub-label" }, "Chế độ nguồn"),
        sourceModeUi.el);
      const strictUi = buildStrictContentToggle(rule.chi_noi_dung);
      const scopeUi = buildScopeCheckboxes(groupKind, rule.data_scope);
      const mcpUi = buildMcpCheckboxes(rule.mcp_server_ids || []);

      const scopeWrap = h("div", { class: "ai-ar-scope-wrap" },
        h("span", { class: "ai-ar-sub-label" }, "Phạm vi dữ liệu được phép dùng:"),
        scopeUi.el);
      const mcpWrap = h("div", { class: "ai-ar-mcp-wrap" },
        h("span", { class: "ai-ar-sub-label" }, "Máy chủ MCP được phép dùng:"),
        mcpUi.el);

      wireSourceModeControls(sourceModeUi, sourceModeField, strictUi, scopeWrap, mcpWrap, mcpUi);

      rowRefs[groupKind] = {
        batCb: batCb,
        sourceSel: sourceSel,
        modeSel: modeSel,
        dungKbCb: sourceModeUi.kbCb,
        dungCongCuCb: sourceModeUi.mcpCb,
        chiNoiDungCb: strictUi.cb,
        dung_cong_cu_kb: rule.dung_cong_cu_kb === undefined ? true : Boolean(rule.dung_cong_cu_kb),
        scopeCheckboxes: scopeUi.checkboxes,
        mcpCheckboxes: mcpUi.checkboxes,
      };

      const root = h("div", {
        id: "ai-ar-row-" + groupKind,
        class: "ai-ar-group-card",
        "data-group-kind": groupKind,
        "data-audience": groupKind,
      },
        h("div", { class: "ai-ar-group-head" },
          h("label", { class: "ai-ar-toggle-row" }, batCb, h("strong", {}, title)),
          groupKind === "nguoi_la"
            ? h("span", { class: "pill warn" }, "Chỉ phạm trù công khai")
            : h("span", { class: "pill" }, "Tất cả phạm trù"),
          makeCardSaveBtn()),
        h("div", { class: "ai-ar-group-controls" },
          h("div", { class: "field" }, h("label", {}, "Nguồn AI"), sourceSel),
          h("div", { class: "field" }, h("label", {}, "Chế độ"), modeSel),
          sourceModeField),
        strictUi.el,
        missingSrcWarn,
        scopeWrap,
        mcpWrap);
      return compactRule(root, "rule:" + groupKind, title, groupKind === "nguoi_la" ? "Chỉ dữ liệu công khai" : "Tất cả phạm trù", rowRefs[groupKind]);
    }

    function renderOpenPickerBodies() {
      if (pickerState.nguoi_cu_the.open) renderPickerBody("nguoi_cu_the");
      if (pickerState.nhom.open) renderPickerBody("nhom");
    }

    async function fetchGroupConversationsFallback(reqSeq) {
      contactsState.conversationsChecked = true;
      try {
        const convRes = await ctx.api(buildScopedPath(ctx, "/api/conversations"), "GET");
        if (reqSeq !== contactsState.seq) return;
        if (convRes && !convRes.error) {
          contactsState.groups = extractGroupThreadsFromConversations(convRes);
        }
      } catch (_convErr) {
        // Bỏ qua lỗi fallback conversations để vẫn hiển thị trạng thái rỗng
      }
    }

    async function loadContactsForPicker(groupKind, force) {
      const curUid = (ctx && ctx.S && ctx.S.uid) ? String(ctx.S.uid).trim() : "";
      if (curUid !== contactsState.accountUid) {
        contactsState.accountUid = curUid;
        contactsState.loaded = false;
        contactsState.loading = false;
        contactsState.error = "";
        contactsState.friends = [];
        contactsState.groups = [];
        contactsState.conversationsChecked = false;
      }
      if (contactsState.loading && !force) {
        renderOpenPickerBodies();
        return;
      }
      if (contactsState.loaded && !force && !contactsState.error) {
        if (groupKind === "nhom" && contactsState.groups.length === 0 && !contactsState.conversationsChecked) {
          contactsState.loading = true;
          contactsState.error = "";
          const convSeq = ++contactsState.seq;
          renderOpenPickerBodies();
          try {
            await fetchGroupConversationsFallback(convSeq);
          } finally {
            if (convSeq === contactsState.seq) {
              contactsState.loading = false;
              renderOpenPickerBodies();
            }
          }
          return;
        }
        renderOpenPickerBodies();
        return;
      }

      contactsState.loading = true;
      contactsState.error = "";
      const reqSeq = ++contactsState.seq;
      renderOpenPickerBodies();

      try {
        const res = await ctx.api(buildScopedPath(ctx, force ? "/api/contacts?force=1" : "/api/contacts"), "GET");
        if (reqSeq !== contactsState.seq) return;
        if (!res || res.error) {
          const baseErr = String((res && res.error) || "Không tải được danh bạ");
          const retryNote = (res && res.retry_after_seconds)
            ? " (thử lại sau " + res.retry_after_seconds + "s)"
            : "";
          contactsState.error = baseErr + retryNote;
          return;
        }
        const extracted = extractContactsFromResponse(res, curUid);
        contactsState.friends = extracted.friends;
        contactsState.groups = extracted.groups;
        contactsState.loaded = true;
        contactsState.error = "";
        if (force) contactsState.conversationsChecked = false;

        const needGroupFallback = (groupKind === "nhom" || pickerState.nhom.open) &&
          contactsState.groups.length === 0 &&
          !contactsState.conversationsChecked;
        if (needGroupFallback) {
          await fetchGroupConversationsFallback(reqSeq);
        }
      } catch (err) {
        if (reqSeq !== contactsState.seq) return;
        contactsState.error = String((err && err.message) || err || "Không tải được danh bạ");
      } finally {
        if (reqSeq === contactsState.seq) {
          contactsState.loading = false;
          renderOpenPickerBodies();
        }
      }
    }

    function renderPickerBody(groupKind) {
      const ref = pickerRefs[groupKind];
      if (!ref || !ref.bodyEl) return;
      const isUser = groupKind === "nguoi_cu_the";
      const pState = pickerState[groupKind];

      if (contactsState.loading) {
        putNodes(ctx, ref.bodyEl, h("p", { class: "inote ai-ar-picker-status" }, "Đang tải danh bạ…"));
        return;
      }

      if (contactsState.error) {
        const retryBtn = h("button", {
          type: "button",
          class: "btn sm",
          onclick: () => {
            loadContactsForPicker(groupKind, true);
          },
        }, "Thử lại");
        putNodes(ctx, ref.bodyEl,
          h("div", { class: "notice bad ai-ar-picker-err" },
            h("p", {}, "Không tải được danh bạ: " + formatErrorText(contactsState.error)),
            retryBtn));
        return;
      }

      const sourceList = isUser ? contactsState.friends : contactsState.groups;
      if (sourceList.length === 0) {
        putNodes(ctx, ref.bodyEl,
          h("p", { class: "inote ai-ar-picker-empty" },
            isUser ? "Danh bạ hiện chưa có liên hệ khả dụng." : "Chưa có nhóm khả dụng trong danh bạ."));
        return;
      }

      const filtered = filterPickerEntries(sourceList, pState.query);
      if (filtered.length === 0) {
        putNodes(ctx, ref.bodyEl,
          h("p", { class: "inote ai-ar-picker-empty" }, "Không tìm thấy kết quả phù hợp."));
        return;
      }

      const existingIdxById = Object.create(null);
      const currentRules = Array.isArray(state.config[groupKind]) ? state.config[groupKind] : [];
      for (let i = 0; i < currentRules.length; i++) {
        const cid = String((currentRules[i] && currentRules[i].id) || "").trim();
        if (cid && !hasOwn(existingIdxById, cid)) {
          existingIdxById[cid] = i;
        }
      }

      const items = filtered.map((entry) => {
        const hasExisting = hasOwn(existingIdxById, entry.id);
        const existingIdx = hasExisting ? existingIdxById[entry.id] : -1;
        const isCurrent = hasExisting && pState.replaceIdx === existingIdx;
        const isAdded = hasExisting && !isCurrent;
        let itemCls = "ai-ar-picker-item";
        if (isCurrent) itemCls += " is-current";
        else if (isAdded) itemCls += " is-added";

        const metaKids = [h("span", { class: "ai-ar-picker-id" }, entry.id)];
        if (!isUser && entry.member_count > 0) {
          metaKids.push(h("span", { class: "ai-ar-picker-members" }, String(entry.member_count) + " thành viên"));
        }

        let statusPill = null;
        if (isCurrent) {
          statusPill = h("span", { class: "pill ok ai-ar-picker-pill" }, "Đang chọn");
        } else if (isAdded) {
          statusPill = h("span", { class: "pill muted ai-ar-picker-pill" }, "Đã thêm");
        }

        const itemBtn = h("button", {
          type: "button",
          role: "option",
          class: itemCls,
          disabled: hasExisting,
          "data-pick-id": entry.id,
          "data-pick-label": entry.name,
          onclick: () => {
            if (hasExisting) return;
            syncMatrixDraftToState();
            const nextLabel = entry.name || entry.id;
            if (pState.replaceIdx >= 0 && state.config[groupKind][pState.replaceIdx]) {
              const prevRule = state.config[groupKind][pState.replaceIdx];
              state.config[groupKind][pState.replaceIdx] = Object.assign({}, prevRule, {
                id: entry.id,
                label: nextLabel,
                ten: nextLabel,
              });
            } else {
              let alreadyAdded = false;
              for (let k = 0; k < state.config[groupKind].length; k++) {
                const curId = String((state.config[groupKind][k] && state.config[groupKind][k].id) || "").trim();
                if (curId === entry.id) {
                  alreadyAdded = true;
                  break;
                }
              }
              if (!alreadyAdded) {
                state.config[groupKind].push(normalizeSpecificRule({
                  id: entry.id,
                  label: nextLabel,
                  bat: true,
                  che_do: "tu_gui",
                }));
              }
            }
            pState.open = false;
            pState.query = "";
            pState.replaceIdx = -1;
            markCfgDirty();
            renderMatrix();
          },
        },
          h("span", { class: "ai-ar-picker-item-main" },
            h("strong", { class: "ai-ar-picker-name" }, entry.name),
            h("span", { class: "ai-ar-picker-meta" }, metaKids)),
          statusPill);
        if (hasExisting) itemBtn.disabled = true;
        return itemBtn;
      });

      putNodes(ctx, ref.bodyEl, h("div", { class: "ai-ar-picker-list", role: "listbox" }, items));
    }

    function buildPickerPanel(groupKind) {
      const isUser = groupKind === "nguoi_cu_the";
      const pState = pickerState[groupKind];
      const prefix = isUser ? "ai-ar-user-picker" : "ai-ar-group-picker";
      const titleText = pState.replaceIdx >= 0
        ? (isUser ? "Đổi người từ danh bạ" : "Đổi nhóm từ danh bạ")
        : (isUser ? "Chọn người từ danh bạ" : "Chọn nhóm từ danh bạ");

      const refreshBtn = h("button", {
        id: prefix + "-refresh",
        type: "button",
        class: "btn sm",
        onclick: () => {
          loadContactsForPicker(groupKind, true);
        },
      }, "Làm mới");

      const closeBtn = h("button", {
        id: prefix + "-close",
        type: "button",
        class: "btn sm",
        onclick: () => {
          pState.open = false;
          pState.replaceIdx = -1;
          renderMatrix();
        },
      }, "Đóng");

      const searchIn = h("input", {
        id: prefix + "-search",
        type: "search",
        class: "ai-ar-picker-search",
        autocomplete: "off",
        value: pState.query,
        placeholder: isUser ? "Tìm theo tên trong danh bạ…" : "Tìm theo tên nhóm…",
        "aria-label": isUser ? "Tìm theo tên trong danh bạ" : "Tìm theo tên nhóm",
      });
      searchIn.value = pState.query;
      searchIn.addEventListener("input", () => {
        pState.query = String(searchIn.value || "");
        renderPickerBody(groupKind);
      });

      const bodyEl = h("div", { id: prefix + "-body", class: "ai-ar-picker-body" });
      const rootEl = h("div", {
        id: prefix,
        class: "ai-ar-picker",
        hidden: !pState.open,
      },
        h("div", { class: "ai-ar-picker-head" },
          h("strong", {}, titleText),
          h("div", { class: "ai-ar-picker-head-actions" }, refreshBtn, closeBtn)),
        h("div", { class: "ai-ar-picker-search-wrap" }, searchIn),
        bodyEl);
      rootEl.hidden = !pState.open;

      pickerRefs[groupKind] = {
        rootEl: rootEl,
        searchIn: searchIn,
        bodyEl: bodyEl,
      };
      renderPickerBody(groupKind);
      return rootEl;
    }

    function createSpecificRow(groupKind, item, idx) {
      const isUser = groupKind === "nguoi_cu_the";
      const ruleId = String(item.id || "").trim();
      const ruleLabel = String(item.label || item.ten || ruleId || "").trim();

      const batCb = h("input", { type: "checkbox", "data-ar-field": "bat" });
      batCb.checked = Boolean(item.bat);
      const sourceSel = buildSourceSelect(item.ai_source_id);
      const missingSrcWarn = attachSourceWarning(sourceSel);
      const modeSel = buildModeSelect(item.che_do);
      const sourceModeUi = buildSourceModeCheckboxes(item.dung_kb, item.dung_cong_cu);
      const sourceModeField = h("div", { class: "field ai-ar-source-mode-field", role: "group", "aria-label": "Chế độ nguồn" },
        h("span", { class: "ai-ar-sub-label" }, "Chế độ nguồn"),
        sourceModeUi.el);
      const strictUi = buildStrictContentToggle(item.chi_noi_dung);
      const scopeUi = buildScopeCheckboxes(groupKind, item.data_scope);
      const mcpUi = buildMcpCheckboxes(item.mcp_server_ids || []);

      const scopeWrap = h("div", { class: "ai-ar-scope-wrap" },
        h("span", { class: "ai-ar-sub-label" }, "Phạm vi dữ liệu:"),
        scopeUi.el);
      const mcpWrap = h("div", { class: "ai-ar-mcp-wrap" },
        h("span", { class: "ai-ar-sub-label" }, "Máy chủ MCP được phép dùng:"),
        mcpUi.el);

      wireSourceModeControls(sourceModeUi, sourceModeField, strictUi, scopeWrap, mcpWrap, mcpUi);

      const changeBtn = h("button", {
        type: "button",
        class: "btn sm ai-ar-change-target",
        onclick: () => {
          syncMatrixDraftToState();
          const pState = pickerState[groupKind];
          pState.open = true;
          pState.replaceIdx = idx;
          pState.query = "";
          renderMatrix();
          if (pickerRefs[groupKind] && pickerRefs[groupKind].searchIn) {
            pickerRefs[groupKind].searchIn.focus();
          }
          loadContactsForPicker(groupKind, false);
        },
      }, "Đổi");

      const removeBtn = h("button", {
        type: "button",
        class: "btn sm danger",
        onclick: () => {
          syncMatrixDraftToState();
          state.config[groupKind].splice(idx, 1);
          const pState = pickerState[groupKind];
          if (pState.replaceIdx === idx) {
            pState.open = false;
            pState.replaceIdx = -1;
          } else if (pState.replaceIdx > idx) {
            pState.replaceIdx -= 1;
          }
          markCfgDirty();
          renderMatrix();
        },
      }, "Xoá");

      const ref = {
        id: ruleId,
        label: ruleLabel,
        batCb: batCb,
        sourceSel: sourceSel,
        modeSel: modeSel,
        dungKbCb: sourceModeUi.kbCb,
        dungCongCuCb: sourceModeUi.mcpCb,
        chiNoiDungCb: strictUi.cb,
        dung_cong_cu_kb: item.dung_cong_cu_kb === undefined ? true : Boolean(item.dung_cong_cu_kb),
        scopeCheckboxes: scopeUi.checkboxes,
        mcpCheckboxes: mcpUi.checkboxes,
      };
      rowRefs[groupKind].push(ref);

      const identityEl = h("span", { class: "ai-ar-specific-identity ai-src-row-name" },
        h("strong", { class: "ai-ar-specific-name", "data-ar-field": "label" },
          ruleLabel || (isUser ? "Chưa chọn người" : "Chưa chọn nhóm")),
        ruleId ? h("span", { class: "pill muted ai-ar-specific-id", "data-ar-field": "id" }, ruleId) : null);

      const root = h("div", {
        class: "ai-ar-group-card ai-ar-specific-row",
        "data-group-kind": groupKind,
        "data-rule-id": ruleId,
        "data-rule-label": ruleLabel,
      },
        h("div", { class: "ai-ar-group-head" },
          h("label", { class: "ai-ar-toggle-row" }, batCb, h("span", {}, isUser ? "Bật cho người này" : "Bật cho nhóm này")),
          h("div", { class: "ai-ar-specific-actions" }, makeCardSaveBtn(), changeBtn, removeBtn)),
        h("div", { class: "ai-ar-group-controls" },
          h("div", { class: "field" }, h("label", {}, "Nguồn AI"), sourceSel),
          h("div", { class: "field" }, h("label", {}, "Chế độ"), modeSel),
          sourceModeField),
        strictUi.el,
        missingSrcWarn,
        scopeWrap,
        mcpWrap);
      return compactRule(root, "rule:" + groupKind + ":" + ruleId, identityEl, isUser ? "Người cụ thể" : "Nhóm cụ thể", ref);
    }

    function handleToggleAddPicker(groupKind) {
      syncMatrixDraftToState();
      const pState = pickerState[groupKind];
      if (pState.open && pState.replaceIdx === -1) {
        pState.open = false;
        renderMatrix();
        return;
      }
      pState.open = true;
      pState.replaceIdx = -1;
      pState.query = "";
      renderMatrix();
      if (pickerRefs[groupKind] && pickerRefs[groupKind].searchIn) {
        pickerRefs[groupKind].searchIn.focus();
      }
      loadContactsForPicker(groupKind, false);
    }

    function renderMatrix() {
      rowRefs.nguoi_la = null;
      rowRefs.danh_ba = null;
      rowRefs.nguoi_cu_the = [];
      rowRefs.nhom = [];
      pickerRefs.nguoi_cu_the = null;
      pickerRefs.nhom = null;

      const strangerCard = createFixedGroupRow("nguoi_la", "Người lạ", state.config.nguoi_la);
      const friendCard = createFixedGroupRow("danh_ba", "Danh bạ", state.config.danh_ba);

      const addUserBtn = h("button", {
        id: "ai-ar-add-user",
        type: "button",
        class: "btn sm",
        onclick: () => {
          handleToggleAddPicker("nguoi_cu_the");
        },
      }, "+ Chọn người từ danh bạ");

      const userPickerEl = buildPickerPanel("nguoi_cu_the");
      const userRows = state.config.nguoi_cu_the.length > 0
        ? state.config.nguoi_cu_the.map((u, idx) => createSpecificRow("nguoi_cu_the", u, idx))
        : [h("p", { class: "inote" }, "Chưa có cấu hình riêng cho người cụ thể.")];

      const specificUsersSec = h("div", { id: "ai-ar-specific-users", class: "ai-ar-specific-sec" },
        h("div", { class: "ai-ar-specific-head" },
          h("strong", {}, "Người cụ thể"),
          addUserBtn),
        userPickerEl,
        userRows);

      const addGroupBtn = h("button", {
        id: "ai-ar-add-group",
        type: "button",
        class: "btn sm",
        onclick: () => {
          handleToggleAddPicker("nhom");
        },
      }, "+ Chọn nhóm từ danh bạ");

      const groupPickerEl = buildPickerPanel("nhom");
      const groupRows = state.config.nhom.length > 0
        ? state.config.nhom.map((g, idx) => createSpecificRow("nhom", g, idx))
        : [h("p", { class: "inote" }, "Chưa có cấu hình riêng cho nhóm cụ thể.")];

      const specificGroupsSec = h("div", { id: "ai-ar-specific-groups", class: "ai-ar-specific-sec" },
        h("div", { class: "ai-ar-specific-head" },
          h("strong", {}, "Nhóm cụ thể"),
          addGroupBtn),
        groupPickerEl,
        groupRows);

      putNodes(ctx, matrixWrap,
        missingSummaryEl,
        h("p", { class: "inote" }, "Ưu tiên: Người cụ thể > Nhóm cụ thể > Danh bạ > Người lạ"),
        strangerCard,
        friendCard,
        specificUsersSec,
        specificGroupsSec);
      updateMissingSummary();
    }

    function pruneRuleMcpId(rule, deletedId) {
      if (!deletedId) return rule;
      const nextIds = Array.isArray(rule.mcp_server_ids)
        ? rule.mcp_server_ids.filter((id) => id !== deletedId)
        : [];
      return Object.assign({}, rule, { mcp_server_ids: nextIds });
    }

    function buildSpecificListForPut(list, deletedMcpId) {
      const arr = Array.isArray(list) ? list : [];
      const seen = Object.create(null);
      const out = [];
      for (let i = 0; i < arr.length; i++) {
        const r = arr[i];
        const id = String((r && r.id) || "").trim();
        if (!id || hasOwn(seen, id)) continue;
        seen[id] = true;
        out.push(serializeSpecificRuleForPut(pruneRuleMcpId(r, deletedMcpId)));
      }
      return out;
    }

    function buildConfigPayload(extraOpts) {
      const eo = (extraOpts && typeof extraOpts === "object") ? extraOpts : {};
      syncMatrixDraftToState();
      const rawCdStr = String(cooldownInput.value == null ? "" : cooldownInput.value).trim();
      const rawCd = rawCdStr === "" ? NaN : Number(rawCdStr);
      const cooldownVal = Number.isFinite(rawCd) ? Math.max(0, Math.min(MAX_COOLDOWN_S, Math.round(rawCd))) : 30;
      const rawMc = Number(minConfInput.value);
      const minConfVal = Number.isFinite(rawMc) ? Math.max(0.15, Math.min(0.95, rawMc)) : 0.25;

      // Đảm bảo người lạ chỉ giữ phạm trù công khai
      const publicSet = Object.create(null);
      for (let i = 0; i < state.categories.length; i++) {
        if (state.categories[i] && state.categories[i].cong_khai === true) {
          publicSet[state.categories[i].id] = true;
        }
      }
      const strangerScopes = [];
      for (let i = 0; i < state.config.nguoi_la.data_scope.length; i++) {
        const sid = state.config.nguoi_la.data_scope[i];
        if (hasOwn(publicSet, sid)) strangerScopes.push(sid);
      }

      const deletedMcpId = String(eo.pruneMcpId || "").trim();
      const nguoiLaRule = normalizeRule(pruneRuleMcpId(Object.assign({}, state.config.nguoi_la, { data_scope: strangerScopes }), deletedMcpId));
      const danhBaRule = normalizeRule(pruneRuleMcpId(state.config.danh_ba, deletedMcpId));
      const nguoiCuTheRules = buildSpecificListForPut(state.config.nguoi_cu_the, deletedMcpId);
      const nhomRules = buildSpecificListForPut(state.config.nhom, deletedMcpId);
      const mcpServers = Array.isArray(eo.mcpServers)
        ? eo.mcpServers
        : serializeMcpServersForPut(state.config.mcp_servers);

      return {
        bat_tong: Boolean(masterToggle.checked),
        gui_cau_chua_du_thong_tin: state.config.gui_cau_chua_du_thong_tin,
        cooldown_s: cooldownVal,
        min_confidence: minConfVal,
        mcp_servers: mcpServers,
        nguoi_la: nguoiLaRule,
        danh_ba: danhBaRule,
        nguoi_cu_the: nguoiCuTheRules,
        nhom: nhomRules,
      };
    }

    // ---- Section 1b: Máy chủ công cụ (MCP) ----
    const mcpListWrap = h("div", { id: "ai-ar-mcp-list", class: "ai-ar-mcp-list" });
    let editingMcpId = "";
    let expandedMcpId = "";
    let mcpRowRefs = [];

    const mcpIdIn = h("input", {
      id: "ai-ar-mcp-id",
      type: "text",
      placeholder: "ID (tự tạo từ tên nếu để trống)",
    });
    const mcpNameIn = h("input", {
      id: "ai-ar-mcp-name",
      type: "text",
      placeholder: "Tên máy chủ (vd: Thời tiết / CRM)",
    });
    const mcpUrlIn = h("input", {
      id: "ai-ar-mcp-url",
      type: "text",
      placeholder: "https://mcp.example.com/mcp",
    });
    const mcpTokenIn = h("input", {
      id: "ai-ar-mcp-token",
      type: "password",
      autocomplete: "off",
      placeholder: "Bearer token tuỳ chọn",
    });
    const mcpTimeoutIn = h("input", {
      id: "ai-ar-mcp-timeout",
      type: "number",
      min: "1",
      max: "60",
      value: "15",
    });
    mcpTimeoutIn.value = "15";
    const mcpAllowPrivateCb = h("input", {
      id: "ai-ar-mcp-allow-private",
      type: "checkbox",
    });
    const mcpClearAuthCb = h("input", {
      id: "ai-ar-mcp-clear-auth",
      type: "checkbox",
    });
    const mcpClearWrap = h("div", { id: "ai-ar-mcp-clear-wrap", class: "ai-ar-mcp-clear-wrap", hidden: true },
      h("label", { class: "ai-ar-toggle-row", for: "ai-ar-mcp-clear-auth" },
        mcpClearAuthCb,
        h("span", {}, "Xoá khoá xác thực đã lưu")));
    mcpClearWrap.hidden = true;

    const mcpSaveBtn = h("button", {
      id: "ai-ar-mcp-save-btn",
      type: "button",
      class: "btn primary sm",
    }, "Lưu máy chủ MCP");
    const mcpCancelBtn = h("button", {
      id: "ai-ar-mcp-cancel-btn",
      type: "button",
      class: "btn sm",
      hidden: true,
    }, "Huỷ sửa");
    mcpCancelBtn.hidden = true;

    function resetMcpForm() {
      editingMcpId = "";
      mcpIdIn.value = "";
      mcpIdIn.disabled = false;
      mcpNameIn.value = "";
      mcpUrlIn.value = "";
      mcpTokenIn.value = "";
      mcpTokenIn.placeholder = "Bearer token tuỳ chọn";
      mcpTimeoutIn.value = "15";
      mcpAllowPrivateCb.checked = false;
      mcpClearAuthCb.checked = false;
      mcpClearWrap.hidden = true;
      mcpCancelBtn.hidden = true;
      mcpForm.hidden = true;
    }

    // Mở form ở chế độ thêm mới (form ẩn mặc định, giống danh sách nguồn AI: chỉ hiện khi bấm + Thêm / Sửa).
    function openMcpFormForAdd() {
      resetMcpForm();
      mcpForm.hidden = false;
      mcpCancelBtn.hidden = false;
      if (typeof mcpNameIn.focus === "function") mcpNameIn.focus();
    }

    function startEditMcp(srv) {
      editingMcpId = srv.id;
      mcpIdIn.value = srv.id;
      mcpIdIn.disabled = true;
      mcpNameIn.value = srv.name || "";
      mcpUrlIn.value = srv.url || "";
      mcpTokenIn.value = "";
      mcpTokenIn.placeholder = srv.has_auth
        ? ("Đã lưu (" + (srv.auth_hint || "…") + ") — để trống giữ nguyên")
        : "Bearer token tuỳ chọn";
      mcpTimeoutIn.value = String(srv.timeout_s || 15);
      mcpAllowPrivateCb.checked = Boolean(srv.allow_private);
      mcpClearAuthCb.checked = false;
      mcpClearWrap.hidden = !srv.has_auth;
      mcpCancelBtn.hidden = false;
      mcpForm.hidden = false;
      if (typeof mcpForm.scrollIntoView === "function") mcpForm.scrollIntoView({ block: "nearest" });
    }

    function syncMcpRows() {
      for (let i = 0; i < mcpRowRefs.length; i++) {
        const r = mcpRowRefs[i];
        const open = r.id === expandedMcpId;
        r.cardEl.className = "ai-src-row-card ai-ar-mcp-card" + (open ? " is-expanded" : "");
        r.detailEl.hidden = !open;
        r.rowBtn.setAttribute("aria-expanded", open ? "true" : "false");
      }
    }

    function renderMcpList() {
      const servers = Array.isArray(state.config.mcp_servers) ? state.config.mcp_servers : [];
      mcpRowRefs = [];
      if (servers.length === 0) {
        putNodes(ctx, mcpListWrap, h("p", { class: "inote" }, "Chưa có máy chủ MCP nào. Thêm máy chủ HTTP MCP để AI gọi công cụ khi trả lời."));
        return;
      }
      const cards = servers.map((srv) => {
        const testOut = h("div", { class: "ai-ar-mcp-test-out", hidden: true });
        testOut.hidden = true;

        const testMcpBtn = h("button", {
          type: "button",
          class: "btn sm ai-mcp-test-btn",
          onclick: async () => {
            testMcpBtn.disabled = true;
            testOut.hidden = false;
            putNodes(ctx, testOut, h("p", { class: "inote" }, "Đang kiểm tra máy chủ MCP…"));
            let res = null;
            let errMsg = "";
            try {
              res = await runConfirm(
                "/api/ai/autoreply/mcp/test",
                "POST",
                { server_id: srv.id },
                "Xác nhận kiểm tra máy chủ MCP " + (srv.name || srv.id)
              );
            } catch (e) {
              errMsg = String((e && (e.error || e.message)) || e || "Lỗi kiểm tra MCP");
            } finally {
              testMcpBtn.disabled = false;
            }
            if (errMsg) {
              putNodes(ctx, testOut, h("p", { class: "notice bad" }, "Lỗi kiểm tra MCP: " + errMsg));
              return;
            }
            if (!res) {
              testOut.hidden = true;
              putNodes(ctx, testOut);
              return;
            }
            if (res.error) {
              putNodes(ctx, testOut, h("p", { class: "notice bad" }, "Lỗi kiểm tra MCP: " + String(formatErrorText(res.error))));
              return;
            }
            const tools = Array.isArray(res.tools) ? res.tools : [];
            if (tools.length === 0) {
              putNodes(ctx, testOut, h("p", { class: "notice warn" }, "Kết nối thành công nhưng không có công cụ nào (0 công cụ)."));
              return;
            }
            putNodes(ctx, testOut,
              h("div", { class: "ai-ar-mcp-test-summary" },
                h("span", { class: "pill ok" }, "Kết nối OK · " + tools.length + " công cụ")),
              h("div", { class: "ai-ar-mcp-tools-list" },
                tools.map((t) => h("div", { class: "ai-ar-mcp-tool-item" },
                  h("strong", {}, String((t && t.name) || "")),
                  (t && t.description) ? h("span", { class: "inote" }, " — " + String(t.description)) : null))));
          },
        }, "Kiểm tra");

        const editMcpBtn = h("button", {
          type: "button",
          class: "btn sm ai-mcp-edit-btn",
          onclick: () => {
            startEditMcp(srv);
          },
        }, "Sửa");

        const delMcpBtn = h("button", {
          type: "button",
          class: "btn sm danger ai-mcp-del-btn",
          onclick: async () => {
            delMcpBtn.disabled = true;
            try {
              if (typeof ctx.uiConfirm === "function") {
                const ok = await ctx.uiConfirm("Xoá máy chủ MCP \"" + (srv.name || srv.id) + "\"?");
                if (!ok) return;
              }
              const nextServers = serializeMcpServersForPut(
                state.config.mcp_servers.filter((item) => item.id !== srv.id)
              );
              const payload = buildConfigPayload({ mcpServers: nextServers, pruneMcpId: srv.id });
              const res = await runConfirm(
                "/api/ai/autoreply",
                "PUT",
                payload,
                "Xác nhận xoá máy chủ MCP " + (srv.name || srv.id)
              );
              if (!res) return;
              if (res.error) {
                if (ctx.toast) ctx.toast("Xoá máy chủ MCP thất bại: " + formatErrorText(res.error), 4500);
                return;
              }
              state.config = normalizeConfig(res);
              masterToggle.checked = state.config.bat_tong;
              cooldownInput.value = String(state.config.cooldown_s);
              minConfInput.value = String(state.config.min_confidence);
              if (editingMcpId === srv.id) resetMcpForm();
              closeAllPickers();
              renderMcpList();
              renderMatrix();
              if (ctx.toast) ctx.toast("Đã xoá máy chủ MCP " + (srv.name || srv.id));
            } catch (err) {
              if (ctx.toast) ctx.toast("Xoá máy chủ MCP thất bại: " + String((err && err.message) || err || "Lỗi không rõ"), 4500);
            } finally {
              delMcpBtn.disabled = false;
            }
          },
        }, "Xoá");

        // Một dòng gọn mỗi máy chủ (giống danh sách nguồn AI); bấm dòng để mở chi tiết + nút Kiểm tra/Sửa/Xoá.
        const isOpen = srv.id === expandedMcpId;
        const detailEl = h("div", { class: "ai-src-detail ai-ar-mcp-detail", hidden: !isOpen },
          h("div", { class: "inote ai-ar-mcp-url" }, srv.url),
          h("div", { class: "ai-ar-mcp-actions" }, testMcpBtn, editMcpBtn, delMcpBtn),
          testOut);
        detailEl.hidden = !isOpen;
        const rowBtn = h("button", {
          type: "button",
          class: "ai-src-row ai-ar-mcp-row",
          "aria-expanded": isOpen ? "true" : "false",
          onclick: () => {
            expandedMcpId = expandedMcpId === srv.id ? "" : srv.id;
            syncMcpRows();
          },
        },
          h("span", { class: "ai-src-row-name" }, srv.name || srv.id),
          h("span", { class: "ai-src-row-type" }, srv.id),
          h("span", { class: "ai-src-row-model" }, srv.url),
          h("span", { class: "pill" }, srv.timeout_s + "s"),
          srv.has_auth ? h("span", { class: "pill ok" }, "Đã lưu khoá (" + (srv.auth_hint || "…") + ")") : null,
          srv.allow_private ? h("span", { class: "pill warn" }, "Cho phép LAN/nội bộ") : null);
        const cardEl = h("div", {
          class: "ai-src-row-card ai-ar-mcp-card" + (isOpen ? " is-expanded" : ""),
          "data-mcp-id": srv.id,
        }, rowBtn, detailEl);
        mcpRowRefs.push({ id: srv.id, cardEl, detailEl, rowBtn });
        return cardEl;
      });
      putNodes(ctx, mcpListWrap, cards);
    }

    async function handleSaveMcpServer() {
      const name = String(mcpNameIn.value || "").trim();
      let id = String(mcpIdIn.value || "").trim();
      if (!editingMcpId && !id) {
        id = slugifyMcpId(name);
      }
      if (!name) {
        if (ctx.toast) ctx.toast("Vui lòng nhập tên máy chủ MCP.", 4000);
        return;
      }
      if (!id || !/^[a-zA-Z0-9_-]{1,64}$/.test(id)) {
        if (ctx.toast) ctx.toast("ID máy chủ MCP không hợp lệ (chỉ gồm chữ, số, _ hoặc -).", 4000);
        return;
      }
      if (!editingMcpId && state.config.mcp_servers.some((s) => s.id === id)) {
        if (ctx.toast) ctx.toast("ID máy chủ MCP đã tồn tại: " + id, 4000);
        return;
      }
      const url = String(mcpUrlIn.value || "").trim();
      if (!/^https?:\/\/\S+$/i.test(url)) {
        if (ctx.toast) ctx.toast("Vui lòng nhập URL HTTP(S) hợp lệ cho máy chủ MCP.", 4000);
        return;
      }
      const rawT = Number(mcpTimeoutIn.value);
      const timeoutS = (mcpTimeoutIn.value !== "" && Number.isFinite(rawT))
        ? Math.max(1, Math.min(60, Math.round(rawT)))
        : 15;
      const allowPrivate = Boolean(mcpAllowPrivateCb.checked);
      const authToken = String(mcpTokenIn.value || "").trim();
      const clearAuth = Boolean(editingMcpId && !mcpClearWrap.hidden && mcpClearAuthCb.checked);

      const nextEntry = {
        id: id,
        name: name,
        url: url,
        allow_private: allowPrivate,
        timeout_s: timeoutS,
      };
      if (authToken) {
        nextEntry.auth_token = authToken;
      } else if (clearAuth) {
        nextEntry.clear_auth = true;
      }

      const existing = serializeMcpServersForPut(state.config.mcp_servers);
      let nextServers;
      if (editingMcpId) {
        let replaced = false;
        nextServers = existing.map((item) => {
          if (item.id === editingMcpId) {
            replaced = true;
            return nextEntry;
          }
          return item;
        });
        if (!replaced) nextServers.push(nextEntry);
      } else {
        nextServers = existing.concat([nextEntry]);
      }

      const payload = buildConfigPayload({ mcpServers: nextServers });
      const wasEditing = Boolean(editingMcpId);
      mcpSaveBtn.disabled = true;
      try {
        const res = await runConfirm(
          "/api/ai/autoreply",
          "PUT",
          payload,
          wasEditing ? ("Xác nhận cập nhật máy chủ MCP " + name) : ("Xác nhận thêm máy chủ MCP " + name)
        );
        if (!res) return;
        if (res.error) {
          if (ctx.toast) ctx.toast("Lưu máy chủ MCP thất bại: " + formatErrorText(res.error), 4500);
          return;
        }
        state.config = normalizeConfig(res);
        masterToggle.checked = state.config.bat_tong;
        cooldownInput.value = String(state.config.cooldown_s);
        minConfInput.value = String(state.config.min_confidence);
        resetMcpForm();
        closeAllPickers();
        renderMcpList();
        renderMatrix();
        if (ctx.toast) ctx.toast(wasEditing ? ("Đã cập nhật máy chủ MCP " + name) : ("Đã thêm máy chủ MCP " + name));
      } catch (err) {
        if (ctx.toast) ctx.toast("Lưu máy chủ MCP thất bại: " + String((err && err.message) || err || "Lỗi không rõ"), 4500);
      } finally {
        mcpSaveBtn.disabled = false;
      }
    }

    mcpSaveBtn.addEventListener("click", handleSaveMcpServer);
    mcpCancelBtn.addEventListener("click", resetMcpForm);

    const mcpForm = h("form", {
      id: "ai-ar-mcp-form",
      class: "ai-ar-mcp-form",
      onsubmit: (e) => {
        if (e && e.preventDefault) e.preventDefault();
        handleSaveMcpServer();
      },
    },
    h("div", { class: "ai-ar-group-controls" },
      h("div", { class: "field" }, h("label", { for: "ai-ar-mcp-name" }, "Tên máy chủ *"), mcpNameIn),
      h("div", { class: "field" }, h("label", { for: "ai-ar-mcp-id" }, "ID máy chủ (tuỳ chọn)"), mcpIdIn),
      h("div", { class: "field" }, h("label", { for: "ai-ar-mcp-url" }, "URL MCP (HTTP/HTTPS) *"), mcpUrlIn),
      h("div", { class: "field" }, h("label", { for: "ai-ar-mcp-token" }, "Bearer token (tuỳ chọn)"), mcpTokenIn),
      h("div", { class: "field" }, h("label", { for: "ai-ar-mcp-timeout" }, "Timeout (1–60 giây)"), mcpTimeoutIn)),
    h("label", { class: "ai-ar-toggle-row", for: "ai-ar-mcp-allow-private" },
      mcpAllowPrivateCb,
      h("span", {}, "Cho phép IP nội bộ / LAN (chỉ dùng cho máy chủ tin cậy)")),
    mcpClearWrap,
    h("div", { class: "ai-src-actions" }, mcpSaveBtn, mcpCancelBtn));
    mcpForm.hidden = true;

    const mcpAddBtn = h("button", {
      id: "ai-ar-mcp-add-btn",
      type: "button",
      class: "btn primary sm",
      onclick: () => {
        if (!mcpForm.hidden && !editingMcpId) {
          resetMcpForm();
        } else {
          openMcpFormForAdd();
        }
      },
    }, "+ Thêm máy chủ MCP");

    renderMcpList();
    const sectionMcp = makeSection(ctx, "ai-ar-mcp-servers", "Máy chủ công cụ (MCP)",
      h("p", { class: "inote" }, "Khai báo máy chủ MCP qua HTTP để AI tự gọi công cụ khi trả lời (tối đa 4 vòng gọi)."),
      h("div", { class: "ai-ar-mcp-toolbar" }, mcpAddBtn),
      mcpListWrap,
      mcpForm);

    renderMatrix();

    saveCfgBtn.addEventListener("click", async () => {
      const payload = buildConfigPayload();
      const allRules = [payload.nguoi_la, payload.danh_ba].concat(payload.nguoi_cu_the || [], payload.nhom || []);
      for (let i = 0; i < allRules.length; i++) {
        const r = allRules[i];
        if (r && !r.dung_kb && !r.dung_cong_cu) {
          if (ctx.toast) ctx.toast("Lưu cấu hình thất bại: " + formatErrorText("phai_chon_it_nhat_mot_nguon"), 4500);
          return;
        }
      }

      saveCfgBtn.disabled = true;
      try {
        const res = await runConfirm("/api/ai/autoreply", "PUT", payload, "Xác nhận lưu cấu hình tự trả lời");
        if (!res) return;
        if (res.error) {
          if (ctx.toast) ctx.toast("Lưu cấu hình thất bại: " + formatErrorText(res.error), 4500);
          return;
        }
        state.config = normalizeConfig(res);
        masterToggle.checked = state.config.bat_tong;
        cooldownInput.value = String(state.config.cooldown_s);
        minConfInput.value = String(state.config.min_confidence);
        closeAllPickers();
        renderMcpList();
        renderMatrix();
        setCfgDirty(false);
        if (ctx.toast) ctx.toast("Đã lưu cấu hình tự trả lời");
      } catch (err) {
        if (ctx.toast) ctx.toast("Lưu cấu hình thất bại: " + String((err && err.message) || err || "Lỗi không rõ"), 4500);
      } finally {
        saveCfgBtn.disabled = false;
      }
    });

    const section2 = makeSection(ctx, "ai-ar-matrix-card", "Ma trận cấu hình theo nhóm", matrixWrap);

    // ---- Section 3: Kho dữ liệu theo phạm trù ----
    const catLabelIn = h("input", {
      id: "ai-kb-cat-label",
      type: "text",
      placeholder: "Tên phạm trù (vd: Bảng giá, Chính sách bảo hành…)",
    });
    const catDescIn = h("input", {
      id: "ai-kb-cat-desc",
      type: "text",
      placeholder: "Mô tả ngắn giúp AI định tuyến câu hỏi",
    });
    const catSourceTypeSel = h("select", {
      id: "ai-kb-cat-source-type",
      "aria-label": "Loại nguồn dữ liệu",
    },
    h("option", { value: "upload", selected: true }, "Upload cục bộ (.txt / .md)"),
    h("option", { value: "mcp" }, "MCP server (P2b)"),
    h("option", { value: "drive" }, "Google Drive (P2b)"),
    h("option", { value: "online" }, "Kho online (Web / Tài liệu)"));
    catSourceTypeSel.value = "upload";

    const sourceFieldsWrap = h("div", { id: "ai-kb-source-fields", class: "ai-kb-source-fields" });
    let createConnectorCtrl = buildConnectorFields(ctx, {
      mode: "create",
      sourceType: "upload",
      containerEl: sourceFieldsWrap,
    });
    catSourceTypeSel.addEventListener("change", () => {
      const nextType = normalizeSourceType(catSourceTypeSel.value);
      createConnectorCtrl = buildConnectorFields(ctx, {
        mode: "create",
        sourceType: nextType,
        containerEl: sourceFieldsWrap,
      });
    });

    const catPublicCb = h("input", { id: "ai-kb-cat-public", type: "checkbox" });
    const catSubmitBtn = h("button", { id: "ai-kb-cat-submit", type: "submit", class: "btn primary sm" }, "Thêm phạm trù");

    const kbForm = h("form", {
      id: "ai-kb-create-form",
      class: "ai-kb-form ai-add-form", hidden: true,
      onsubmit: async (e) => {
        if (e && e.preventDefault) e.preventDefault();
        const label = String(catLabelIn.value || "").trim();
        const description = String(catDescIn.value || "").trim();
        const cong_khai = Boolean(catPublicCb.checked);
        const sourceType = normalizeSourceType(catSourceTypeSel.value);
        if (!label) {
          if (ctx.toast) ctx.toast("Vui lòng nhập tên phạm trù.", 4000);
          return;
        }
        const conn = createConnectorCtrl
          ? createConnectorCtrl.getValues()
          : { source_type: sourceType, source_config: {}, auth_token: "" };
        const connErr = validateConnectorConfig(sourceType, conn.source_config);
        if (connErr) {
          if (ctx.toast) ctx.toast(connErr, 4000);
          return;
        }
        const payload = {
          label: label,
          cong_khai: cong_khai,
          description: description,
          source_type: sourceType,
          source_config: conn.source_config,
        };
        if (conn.auth_token) {
          payload.auth_token = conn.auth_token;
        }

        catSubmitBtn.disabled = true;
        try {
          const res = await runConfirm("/api/ai/kb/categories", "POST", payload, "Xác nhận thêm phạm trù dữ liệu");
          if (!res) return;
          if (res.error) {
            if (ctx.toast) ctx.toast("Không tạo được phạm trù: " + formatErrorText(res.error), 4500);
            return;
          }
          kbForm.hidden = true;
          catAddBtn.setAttribute("aria-expanded", "false");
          catLabelIn.value = "";
          catDescIn.value = "";
          catPublicCb.checked = false;
          catSourceTypeSel.value = "upload";
          createConnectorCtrl = buildConnectorFields(ctx, {
            mode: "create",
            sourceType: "upload",
            containerEl: sourceFieldsWrap,
          });
          syncMatrixDraftToState();
          await reloadCategoriesAndDocs();
          renderKbList();
          renderMatrix();
          if (ctx.toast) ctx.toast("Đã thêm phạm trù " + label);
        } catch (err) {
          if (ctx.toast) ctx.toast("Không tạo được phạm trù: " + String((err && err.message) || err || "Lỗi không rõ"), 4500);
        } finally {
          catSubmitBtn.disabled = false;
        }
      },
    },
    h("div", { class: "ai-ar-group-controls" },
      h("div", { class: "field" }, h("label", { for: "ai-kb-cat-label" }, "Tên phạm trù"), catLabelIn),
      h("div", { class: "field" }, h("label", { for: "ai-kb-cat-desc" }, "Mô tả"), catDescIn),
      h("div", { class: "field" }, h("label", { for: "ai-kb-cat-source-type" }, "Loại nguồn dữ liệu"), catSourceTypeSel)),
    sourceFieldsWrap,
    h("div", { class: "ai-kb-form-foot" },
      h("label", { class: "ai-ar-toggle-row", for: "ai-kb-cat-public" }, catPublicCb, h("span", {}, "Công khai — cho phép người lạ dùng")),
      catSubmitBtn));

    const kbListWrap = h("div", { id: "ai-kb-cat-list", class: "ai-src-list" });

    let onlinePollTimer = null;
    let onlinePollIterations = 0;
    let onlinePollActive = false;
    let onlinePollWasConnected = Boolean(targetEl.isConnected);

    function stopOnlinePoll() {
      onlinePollActive = false;
      if (onlinePollTimer !== null) {
        clearTimeout(onlinePollTimer);
        onlinePollTimer = null;
      }
      onlinePollIterations = 0;
    }
    targetEl._aiKbOnlinePollStop = stopOnlinePoll;

    function isPollTargetAlive() {
      if (targetEl.isConnected) onlinePollWasConnected = true;
      return onlinePollActive && targetEl._aiKbOnlinePollStop === stopOnlinePoll && (!onlinePollWasConnected || targetEl.isConnected);
    }

    const ONLINE_POLL_MAX = 400;   // 40 lượt × 3 s + 360 lượt × 10 s ≈ 62 phút

    function hasAnySyncingOnline() {
      for (let i = 0; i < state.categories.length; i++) {
        const c = state.categories[i];
        if (c && normalizeSourceType(c.source_type) === "online" && c.online_status && c.online_status.syncing) {
          return true;
        }
      }
      return false;
    }

    function scheduleOnlinePoll() {
      if (onlinePollTimer !== null) return;
      if (onlinePollIterations >= ONLINE_POLL_MAX) {
        stopOnlinePoll();
        return;
      }
      if (targetEl.isConnected) onlinePollWasConnected = true;
      onlinePollActive = true;
      onlinePollTimer = setTimeout(async () => {
        onlinePollTimer = null;
        if (!isPollTargetAlive()) {
          stopOnlinePoll();
          return;
        }
        onlinePollIterations += 1;
        try {
          await reloadCategoriesAndDocs();
          if (!isPollTargetAlive()) {
            stopOnlinePoll();
            return;
          }
          // 18/12: dựng lại cả danh sách mỗi 3 giây làm MẤT form «Cấu hình nguồn» đang mở (gõ dở, bấm Lưu không ăn) ⇒ khi form đang mở thì chỉ làm mới dữ liệu, hoãn vẽ lại.
          if (!targetEl.querySelector(".ai-kb-source-edit:not([hidden])")) renderKbList();
          if (hasAnySyncingOnline() && onlinePollIterations < ONLINE_POLL_MAX) {
            scheduleOnlinePoll();
          } else {
            stopOnlinePoll();
          }
        } catch (_err) {
          if (isPollTargetAlive() && onlinePollIterations < ONLINE_POLL_MAX) {
            scheduleOnlinePoll();
          } else {
            stopOnlinePoll();
          }
        }
      }, onlinePollIterations < 40 ? 3000 : 10000);   // 18/12: đồng bộ ~700 trang lâu hơn 6 phút ⇒ trước đây vòng hỏi dừng ở 120 lượt, màn hình kẹt «Đang đồng bộ…» số trang cũ
    }

    function buildSourceSummaryNode(cat, sourceType) {
      const cfg = (cat && cat.source_config && typeof cat.source_config === "object") ? cat.source_config : {};
      const kvRows = [];
      const addKv = (k, v) => {
        kvRows.push(h("div", { class: "ai-kb-source-kv" },
          h("span", { class: "ai-kb-source-kv-k" }, k + ":"),
          h("span", { class: "ai-kb-source-kv-v" }, v || "—")));
      };
      if (sourceType === "mcp") {
        addKv("Transport", cfg.mcp_transport || "http");
        addKv("Endpoint", cfg.mcp_endpoint || "—");
        addKv("Target", cfg.mcp_target || "—");
      } else if (sourceType === "drive") {
        addKv("Folder ID", cfg.drive_folder_id || "—");
        if (cfg.drive_account_hint) addKv("Tài khoản", cfg.drive_account_hint);
      } else if (sourceType === "online") {
        addKv("URL", cfg.online_url || "—");
        addKv("Xác thực", cfg.online_auth_type || "none");
        if (cfg.online_auth_type === "header" && cfg.online_auth_header) {
          addKv("Header", cfg.online_auth_header);
        }
      }
      if (cat && cat.has_auth) {
        addKv("Xác thực đã lưu", "Đã lưu khoá (" + (cat.auth_hint || "…") + ")");
      }
      if (sourceType === "online") {
        addKv("Tự làm mới", (cfg.online_refresh_time || "03:00") + " mỗi 24 giờ");
        const st = (cat && cat.online_status && typeof cat.online_status === "object") ? cat.online_status : {};
        const previewDocs = (cat && cat.id && Array.isArray(state.docsByCat[cat.id]))
          ? state.docsByCat[cat.id].slice(0, 3)
          : [];
        const docCount = cat && cat.doc_count != null ? cat.doc_count : previewDocs.length;
        const pageCount = st.page_count != null ? st.page_count : docCount;
        const errorCount = Number(st.error_count || 0);
        const statusText = st.syncing
          ? "Đang đồng bộ…"
          : (st.last_sync_at ? "Đồng bộ cuối: " + formatLogTime(st.last_sync_at) : "Chưa đồng bộ");
        const statusPillClass = st.syncing
          ? "pill wip"
          : (errorCount > 0 ? "pill warn" : (st.last_sync_at ? "pill ok" : "pill"));
        const statusNode = h("div", { class: "ai-kb-online-status" },
          h("span", { class: statusPillClass }, statusText),
          h("span", { class: "inote" }, pageCount + " trang · " + errorCount + " lỗi"));

        let errorsNode = null;
        if (Array.isArray(st.recent_errors) && st.recent_errors.length > 0) {
          const errSlice = st.recent_errors.slice(0, 5);
          errorsNode = h("div", { class: "ai-kb-online-errors" },
            h("p", { class: "inote" }, "Lỗi gần đây (" + errSlice.length + "):"),
            errSlice.map((err) => {
              const eObj = (err && typeof err === "object") ? err : { message: String(err || "") };
              const baseMsg = formatErrorText(eObj.message || eObj.error || eObj.code || "") || "Lỗi không rõ";
              const attempts = Number(eObj.attempts || 0);
              const keptDate = formatShortDate(eObj.kept_old_at);
              const details = [];
              if (Number.isFinite(attempts) && attempts > 1) details.push("đã thử " + Math.round(attempts) + " lần");
              if (keptDate) details.push("giữ bản cũ ngày " + keptDate);
              const fullMsg = details.length > 0 ? (baseMsg + " (" + details.join(", ") + ")") : baseMsg;
              return h("div", { class: "ai-kb-online-error-row" },
                eObj.url ? h("span", { class: "ai-kb-online-error-url" }, String(eObj.url)) : null,
                h("span", { class: "ai-kb-online-error-msg" }, fullMsg));
            }));
        }

        const validPreviewDocs = previewDocs.filter((doc) => Boolean(doc && typeof doc === "object"));
        const previewItems = validPreviewDocs.length > 0
          ? validPreviewDocs.map((doc) => {
              const docName = doc.filename || doc.name || doc.id || "—";
              const docSize = doc.size_bytes != null ? doc.size_bytes : doc.size;
              const metaText = formatBytes(docSize) + (doc.chunk_count != null ? (" · " + doc.chunk_count + " đoạn") : "");
              return h("div", { class: "ai-kb-preview-item" },
                h("div", { class: "ai-kb-preview-head" },
                  h("span", { class: "ai-kb-doc-name" }, docName),
                  h("span", { class: "inote" }, metaText)),
                doc.source_url ? h("div", { class: "ai-kb-preview-url" }, String(doc.source_url)) : null,
                h("pre", { class: "ai-kb-preview-md" }, doc.preview || ""));
            })
          : [h("p", { class: "inote" }, "Chưa có tài liệu đồng bộ. Bấm «Đồng bộ ngay» để tải nội dung.")];

        const previewsNode = h("div", { class: "ai-kb-online-previews" },
          h("div", { class: "ai-kb-preview-title" }, "Xem trước tài liệu markdown (tối đa 3):"),
          previewItems);

        return h("div", { class: "ai-kb-source-summary" },
          kvRows,
          statusNode,
          errorsNode,
          previewsNode);
      }
      return h("div", { class: "ai-kb-source-summary" },
        kvRows,
        h("p", { class: "inote" }, "Nguồn này cần P2b để truy hồi trực tiếp (P2a chỉ lưu cấu hình & chặn tự gửi)."));
    }

    function renderKbList() {
      const validCategories = Array.isArray(state.categories)
        ? state.categories.filter((cat) => Boolean(cat && typeof cat === "object"))
        : [];
      if (!validCategories.length) {
        putNodes(ctx, kbListWrap, h("p", { class: "inote" }, "Chưa có phạm trù dữ liệu nào."));
        return;
      }

      const cards = validCategories.map((cat) => {
        const sourceType = normalizeSourceType(cat.source_type);
        const srcDef = hasOwn(KB_SOURCE_DEFS, sourceType) ? KB_SOURCE_DEFS[sourceType] : null;
        const isUpload = sourceType === "upload";
        const isOnline = sourceType === "online";
        const docs = isUpload && Array.isArray(state.docsByCat[cat.id]) ? state.docsByCat[cat.id] : [];
        const docCount = cat.doc_count != null ? cat.doc_count : docs.length;
        const totalBytes = cat.total_bytes != null
          ? cat.total_bytes
          : docs.reduce((acc, d) => acc + Number((d.size_bytes != null ? d.size_bytes : d.size) || 0), 0);
        const onlineSt = (isOnline && cat.online_status && typeof cat.online_status === "object") ? cat.online_status : {};
        const onlineDocs = isOnline && Array.isArray(state.docsByCat[cat.id]) ? state.docsByCat[cat.id] : [];
        const onlinePageCount = onlineSt.page_count != null
          ? onlineSt.page_count
          : (cat.doc_count != null ? cat.doc_count : onlineDocs.length);
        const onlineSyncing = Boolean(onlineSt.syncing);
        const onlineLastSyncAt = onlineSt.last_sync_at || "";
        const onlineErrorCount = Number(onlineSt.error_count || 0);

        const catTitle = cat.label || cat.name || cat.id;

        const togglePubBtn = h("button", {
          type: "button",
          class: "btn sm ai-kb-toggle-pub",
          onclick: async () => {
            togglePubBtn.disabled = true;
            try {
              const nextPub = !cat.cong_khai;
              const res = await runConfirm(
                "/api/ai/kb/categories/" + encodeURIComponent(cat.id),
                "PUT",
                { label: catTitle, description: cat.description || "", cong_khai: nextPub },
                nextPub ? "Xác nhận chuyển phạm trù sang Công khai" : "Xác nhận chuyển phạm trù sang Nội bộ"
              );
              if (!res) return;
              if (res.error) {
                if (ctx.toast) ctx.toast("Cập nhật lỗi: " + formatErrorText(res.error), 4500);
                return;
              }
              syncMatrixDraftToState();
              await reloadCategoriesAndDocs();
              renderKbList();
              renderMatrix();
              if (ctx.toast) ctx.toast("Đã cập nhật quyền phạm trù " + catTitle);
            } catch (err) {
              if (ctx.toast) ctx.toast("Cập nhật lỗi: " + String((err && err.message) || err || "Lỗi không rõ"), 4500);
            } finally {
              togglePubBtn.disabled = false;
            }
          },
        }, cat.cong_khai ? "Chuyển Nội bộ" : "Chuyển Công khai");

        const delCatBtn = h("button", {
          type: "button",
          class: "btn sm danger ai-kb-del-cat",
          onclick: async () => {
            delCatBtn.disabled = true;
            try {
              if (typeof ctx.uiConfirm === "function") {
                const ok = await ctx.uiConfirm("Xoá phạm trù \"" + catTitle + "\" và toàn bộ tài liệu bên trong?");
                if (!ok) return;
              }
              const res = await runConfirm(
                "/api/ai/kb/categories/" + encodeURIComponent(cat.id),
                "DELETE",
                {},
                "Xác nhận xoá phạm trù " + catTitle
              );
              if (!res) return;
              if (res.error) {
                if (ctx.toast) ctx.toast("Xoá phạm trù lỗi: " + formatErrorText(res.error), 4500);
                return;
              }
              syncMatrixDraftToState();
              await reloadCategoriesAndDocs();
              renderKbList();
              renderMatrix();
              if (ctx.toast) ctx.toast("Đã xoá phạm trù " + catTitle);
            } catch (err) {
              if (ctx.toast) ctx.toast("Xoá phạm trù lỗi: " + String((err && err.message) || err || "Lỗi không rõ"), 4500);
            } finally {
              delCatBtn.disabled = false;
            }
          },
        }, "Xoá phạm trù");

        const actionBtns = [togglePubBtn];
        let bodyNodes = [];

        if (isUpload) {
          const docRows = docs.length > 0
            ? docs.map((doc) => {
                const docName = doc.filename || doc.name || doc.id;
                const docSize = doc.size_bytes != null ? doc.size_bytes : doc.size;
                const delDocBtn = h("button", {
                  type: "button",
                  class: "btn sm danger ai-kb-del-doc",
                  onclick: async () => {
                    delDocBtn.disabled = true;
                    try {
                      if (typeof ctx.uiConfirm === "function") {
                        const ok = await ctx.uiConfirm("Xoá tài liệu \"" + docName + "\"?");
                        if (!ok) return;
                      }
                      const res = await runConfirm(
                        "/api/ai/kb/categories/" + encodeURIComponent(cat.id) + "/docs/" + encodeURIComponent(doc.id),
                        "DELETE",
                        {},
                        "Xác nhận xoá tài liệu " + docName
                      );
                      if (!res) return;
                      if (res.error) {
                        if (ctx.toast) ctx.toast("Xoá tài liệu lỗi: " + formatErrorText(res.error), 4500);
                        return;
                      }
                      await reloadCategoriesAndDocs();
                      renderKbList();
                      if (ctx.toast) ctx.toast("Đã xoá tài liệu " + docName);
                    } catch (err) {
                      if (ctx.toast) ctx.toast("Xoá tài liệu lỗi: " + String((err && err.message) || err || "Lỗi không rõ"), 4500);
                    } finally {
                      delDocBtn.disabled = false;
                    }
                  },
                }, "Xoá");

                return h("div", { class: "ai-kb-doc-row" },
                  h("div", { class: "ai-kb-doc-info" },
                    h("span", { class: "ai-kb-doc-name" }, docName),
                    h("span", { class: "inote" }, formatBytes(docSize) + (doc.chunk_count != null ? (" · " + doc.chunk_count + " đoạn") : ""))),
                  delDocBtn);
              })
            : [h("p", { class: "inote" }, "Chưa có tài liệu nào trong phạm trù này.")];

          const uploadIn = h("input", {
            type: "file",
            accept: ".txt,.md,text/plain,text/markdown",
            "data-kb-upload": cat.id,
          });
          uploadIn.addEventListener("change", async () => {
            const file = uploadIn.files && uploadIn.files[0];
            if (!file) return;
            if (uploadBusy) {
              uploadIn.value = "";
              if (ctx.toast) ctx.toast("Đang tải tài liệu khác, vui lòng chờ.", 3500);
              return;
            }
            const fname = String(file.name || "");
            if (!/\.(txt|md)$/i.test(fname)) {
              if (ctx.toast) ctx.toast("Chỉ hỗ trợ tải lên tệp .txt hoặc .md.", 4500);
              uploadIn.value = "";
              return;
            }
            if (Number(file.size || 0) > MAX_KB_FILE_BYTES) {
              if (ctx.toast) ctx.toast("Tệp vượt quá giới hạn 256 KB (262.144 bytes).", 4500);
              uploadIn.value = "";
              return;
            }
            uploadBusy = true;
            uploadIn.disabled = true;
            try {
              const useMultipart = typeof ctx.apiForm === "function" && typeof FormData !== "undefined";
              let payloadArg;
              if (useMultipart) {
                payloadArg = (secret) => {
                  const fd = new FormData();
                  fd.append("confirm", secret);
                  fd.append("file", file, fname);
                  return fd;
                };
              } else {
                const content = await readFileAsText(file);
                payloadArg = { filename: fname, content: content };
              }
              const res = await runConfirm(
                "/api/ai/kb/categories/" + encodeURIComponent(cat.id) + "/docs",
                "POST",
                payloadArg,
                "Xác nhận tải tài liệu vào " + catTitle
              );
              if (!res) return;
              if (res.error) {
                if (ctx.toast) ctx.toast("Tải tài liệu lỗi: " + formatErrorText(res.error), 4500);
                return;
              }
              await reloadCategoriesAndDocs();
              renderKbList();
              if (ctx.toast) ctx.toast("Đã tải lên " + fname);
            } catch (err) {
              if (ctx.toast) ctx.toast("Tải tài liệu lỗi: " + String((err && err.message) || err || "Lỗi không rõ"), 4500);
            } finally {
              uploadBusy = false;
              uploadIn.value = "";
              uploadIn.disabled = false;
            }
          });

          bodyNodes = [
            h("div", { class: "ai-kb-doc-list" }, docRows),
            h("div", { class: "ai-kb-upload-row" },
              h("label", { class: "ai-ar-sub-label" }, "Tải tệp .txt / .md (tối đa 256 KB):"),
              uploadIn),
          ];
        } else {
          const editFieldsHost = h("div", { class: "ai-kb-source-fields" });
          let editCtrl = null;

          const saveSourceBtn = h("button", {
            type: "button",
            class: "btn primary sm ai-kb-save-source-btn",
            onclick: async () => {
              const edited = editCtrl
                ? editCtrl.getValues()
                : { source_type: sourceType, source_config: {}, auth_token: "", clear_auth: false };
              const connErr = validateConnectorConfig(sourceType, edited.source_config);
              if (connErr) {
                if (ctx.toast) ctx.toast(connErr, 4000);
                return;
              }
              const payload = {
                label: catTitle,
                description: cat.description || "",
                cong_khai: Boolean(cat.cong_khai),
                source_type: sourceType,
                source_config: edited.source_config,
              };
              if (edited.auth_token) payload.auth_token = edited.auth_token;
              if (edited.clear_auth) payload.clear_auth = true;

              saveSourceBtn.disabled = true;
              try {
                const res = await runConfirm(
                  "/api/ai/kb/categories/" + encodeURIComponent(cat.id),
                  "PUT",
                  payload,
                  "Xác nhận cập nhật cấu hình nguồn " + catTitle
                );
                if (!res) return;
                if (res.error) {
                  if (ctx.toast) ctx.toast("Cập nhật nguồn lỗi: " + formatErrorText(res.error), 4500);
                  return;
                }
                syncMatrixDraftToState();
                await reloadCategoriesAndDocs();
                renderKbList();
                renderMatrix();
                if (ctx.toast) ctx.toast("Đã cập nhật cấu hình nguồn " + catTitle);
              } catch (err) {
                if (ctx.toast) ctx.toast("Cập nhật nguồn lỗi: " + String((err && err.message) || err || "Lỗi không rõ"), 4500);
              } finally {
                saveSourceBtn.disabled = false;
              }
            },
          }, "Lưu cấu hình nguồn");

          const editFormWrap = h("div", { class: "ai-kb-source-edit", hidden: true },
            editFieldsHost,
            h("div", { class: "ai-kb-source-edit-actions" },
              saveSourceBtn,
              h("button", {
                type: "button",
                class: "btn sm",
                onclick: () => { editFormWrap.hidden = true; },
              }, "Huỷ")));
          editFormWrap.hidden = true;

          const editSourceBtn = h("button", {
            type: "button",
            class: "btn sm ai-kb-edit-source-btn",
            onclick: () => {
              const nextOpen = Boolean(editFormWrap.hidden);
              editFormWrap.hidden = !nextOpen;
              if (nextOpen) {
                editCtrl = buildConnectorFields(ctx, {
                  mode: "edit",
                  sourceType: sourceType,
                  sourceConfig: cat.source_config || {},
                  hasAuth: Boolean(cat.has_auth),
                  authHint: cat.auth_hint || "",
                  containerEl: editFieldsHost,
                });
              }
            },
          }, "Cấu hình nguồn");
          if (isOnline) {
            const syncBtn = h("button", {
              type: "button",
              class: "btn primary sm ai-kb-sync-btn",
              "data-kb-sync": cat.id,
              disabled: onlineSyncing,
              onclick: async () => {
                syncBtn.disabled = true;
                let keepDisabled = onlineSyncing;
                try {
                  const res = await runConfirm(
                    "/api/ai/kb/categories/" + encodeURIComponent(cat.id) + "/sync",
                    "POST",
                    {},
                    "Xác nhận đồng bộ kho online " + catTitle
                  );
                  if (!res) return;
                  if (res.error) {
                    if (ctx.toast) ctx.toast("Đồng bộ lỗi: " + formatErrorText(res.error), 4500);
                    try {
                      await reloadCategoriesAndDocs();
                      renderKbList();
                    } catch (_reloadErr) {}
                    return;
                  }
                  const resSt = (res.status && typeof res.status === "object") ? res.status : {};
                  const syncedPages = resSt.page_count != null ? resSt.page_count : res.page_count;
                  const syncedErrs = Number(resSt.error_count != null ? resSt.error_count : (res.error_count || 0));
                  const isSyncing = Boolean(res.syncing || resSt.syncing);
                  if (isSyncing) {
                    keepDisabled = true;
                    onlinePollIterations = 0;
                    scheduleOnlinePoll();
                  } else {
                    keepDisabled = false;
                  }
                  try {
                    await reloadCategoriesAndDocs();
                    renderKbList();
                  } catch (_reloadErr) {}
                  if (ctx.toast) {
                    if (isSyncing) {
                      ctx.toast("Đang đồng bộ kho online " + catTitle + "…");
                    } else if (syncedPages != null) {
                      ctx.toast("Đã đồng bộ " + catTitle + ": " + syncedPages + " trang" + (syncedErrs > 0 ? (" · " + syncedErrs + " lỗi") : ""));
                    } else {
                      ctx.toast("Đã đồng bộ kho online " + catTitle);
                    }
                  }
                } catch (err) {
                  if (ctx.toast) ctx.toast("Đồng bộ lỗi: " + String((err && err.message) || err || "Lỗi không rõ"), 4500);
                } finally {
                  syncBtn.disabled = keepDisabled;
                }
              },
            }, onlineSyncing ? "Đang đồng bộ…" : "Đồng bộ ngay");
            actionBtns.push(syncBtn);
          }

          actionBtns.push(editSourceBtn);

          bodyNodes = [
            buildSourceSummaryNode(cat, sourceType),
            editFormWrap,
          ];
        }

        actionBtns.push(delCatBtn);

        const root = h("div", { class: "ai-kb-cat-card", "data-cat-id": cat.id },
          h("div", { class: "ai-kb-cat-actions" }, actionBtns),
          cat.description ? h("p", { class: "inote ai-kb-cat-desc" }, cat.description) : null,
          bodyNodes);
        return compactRow(root, "kb:" + cat.id, catTitle, srcDef ? srcDef.label : sourceType,
          () => cat.cong_khai ? "Công khai" : "Nội bộ",
          () => {
            if (isUpload) return docCount + " tài liệu · " + formatBytes(totalBytes);
            if (isOnline) {
              return onlinePageCount + " trang · " +
                (onlineSyncing ? "Đang đồng bộ…" : (onlineLastSyncAt ? "Đồng bộ: " + formatLogTime(onlineLastSyncAt) : "Chưa đồng bộ")) +
                (onlineErrorCount > 0 ? " · " + onlineErrorCount + " lỗi" : "");
            }
            return cat.description || "Kết nối ngoài (P2b)";
          });
      });

      putNodes(ctx, kbListWrap, cards);
    }

    renderKbList();
    if (hasAnySyncingOnline()) {
      scheduleOnlinePoll();
    }
    const catAddBtn = h("button", {
      id: "ai-kb-add", type: "button", class: "btn sm", "aria-expanded": "false",
      onclick: () => {
        kbForm.hidden = !kbForm.hidden;
        catAddBtn.setAttribute("aria-expanded", kbForm.hidden ? "false" : "true");
        if (!kbForm.hidden) catLabelIn.focus();
      },
    }, "+ Thêm phạm trù");
    const section3 = makeSection(ctx, "ai-ar-kb", "Kho dữ liệu theo phạm trù",
      h("div", { class: "ai-src-toolbar" }, catAddBtn), kbForm, kbListWrap);

    function buildGroundingCheckNodes(check) {
      if (!check || typeof check !== "object") {
        return { badge: null, warnings: [] };
      }
      let badge = null;
      const warnings = [];
      if (check.hop_le) {
        badge = h("span", { class: "pill ok" }, "Kiểm căn cứ: ĐẠT");
      } else if (check.loi) {
        badge = h("span", { class: "pill bad" }, "Kiểm căn cứ: LỖI");
        warnings.push(
          h("div", { class: "ai-log-text ai-ar-grounding-warn" },
            "Lỗi kiểm căn cứ: " + formatErrorText(check.loi))
        );
      } else {
        badge = h("span", { class: "pill bad" }, "Kiểm căn cứ: CHƯA ĐẠT");
      }
      if (Array.isArray(check.cau_khong_can_cu) && check.cau_khong_can_cu.length > 0) {
        const items = [];
        for (let i = 0; i < check.cau_khong_can_cu.length; i++) {
          const c = check.cau_khong_can_cu[i];
          if (c != null && String(c).trim()) items.push(String(c).trim());
        }
        if (items.length > 0) {
          warnings.push(
            h("div", { class: "ai-log-text ai-ar-grounding-warn" },
              "Câu không có căn cứ: " + items.join(" | "))
          );
        }
      }
      return { badge: badge, warnings: warnings };
    }

    // ---- Section 4: Kiểm thử nhanh nối đất ----
    const testTextIn = h("input", {
      id: "ai-ar-test-text",
      type: "text",
      placeholder: "Nhập thử câu hỏi của khách hàng…",
    });
    const testGroupSel = h("select", { id: "ai-ar-test-group", "aria-label": "Nhóm kiểm thử" },
      h("option", { value: "stranger", selected: true }, "Người lạ"),
      h("option", { value: "friend" }, "Danh bạ"),
      h("option", { value: "group" }, "Nhóm"));
    testGroupSel.value = "stranger";
    const testIdIn = h("input", {
      id: "ai-ar-test-id",
      type: "text",
      placeholder: "ID người gửi / nhóm (tuỳ chọn)",
    });
    const testRunBtn = h("button", { id: "ai-ar-test-btn", type: "button", class: "btn primary sm" }, "Kiểm tra nối đất");
    const testOutEl = h("div", { id: "ai-ar-test-out", class: "ai-ar-test-out", hidden: true });

    testRunBtn.addEventListener("click", async () => {
      const text = String(testTextIn.value || "").trim();
      if (!text) {
        if (ctx.toast) ctx.toast("Vui lòng nhập nội dung câu hỏi để kiểm thử.", 3500);
        return;
      }
      const groupKind = String(testGroupSel.value || "stranger");
      const targetId = String(testIdIn.value || "").trim();

      testRunBtn.disabled = true;
      testOutEl.hidden = false;
      putNodes(ctx, testOutEl, h("p", { class: "inote" }, "Đang kiểm tra nối đất…"));

      let res = null;
      let errMsg = "";
      try {
        const payload = {
          text: text,
          group: groupKind,
          group_kind: groupKind,
          target_id: targetId,
          call_ai: false,
        };
        res = await runConfirm("/api/ai/autoreply/test", "POST", payload, "Xác nhận kiểm tra nối đất tự trả lời");
      } catch (e) {
        errMsg = String((e && (e.error || e.message)) || e || "Lỗi kiểm thử");
      } finally {
        testRunBtn.disabled = false;
      }

      if (errMsg) {
        putNodes(ctx, testOutEl, h("p", { class: "notice bad" }, "Kiểm thử lỗi: " + errMsg));
        return;
      }
      if (!res) {
        testOutEl.hidden = true;
        putNodes(ctx, testOutEl);
        return;
      }
      if (res.error) {
        putNodes(ctx, testOutEl, h("p", { class: "notice bad" }, "Kiểm thử lỗi: " + String(formatErrorText(res.error))));
        return;
      }

      const isMatched = Boolean(res.match || res.matched);
      const isGrounded = Boolean(res.grounded);
      const confVal = Number(res.confidence != null ? res.confidence : (res.retrieval && res.retrieval.confidence) || 0);
      const confText = Number.isFinite(confVal) ? (Math.round(confVal * 100) + "% (" + confVal.toFixed(2) + ")") : "0%";
      const catLabel = res.routed_category_label || (res.retrieval && res.retrieval.routed_category_label) || res.routed_category_id || "Không có";
      const snippets = Array.isArray(res.snippets)
        ? res.snippets
        : (res.retrieval && Array.isArray(res.retrieval.snippets) ? res.retrieval.snippets : []);

      const snippetNodes = snippets.length > 0
        ? snippets.map((sn) => h("div", { class: "ai-ar-snippet" },
            sn && sn.filename ? h("div", { class: "inote" }, sn.filename + (sn.score != null ? (" · điểm " + sn.score) : "")) : null,
            h("div", {}, typeof sn === "string" ? sn : String((sn && (sn.text || sn.content)) || ""))))
        : [h("p", { class: "inote" }, "Không tìm thấy đoạn trích khớp.")];

      const reasonCode = res.reason || (!res.dung_cong_cu && res.retrieval && res.retrieval.reason) || "";
      const isToolsMode = Boolean(res.dung_cong_cu);
      const isKbMode = (hasOwn(res, "dung_kb") && res.dung_kb !== undefined && res.dung_kb !== null)
        ? Boolean(res.dung_kb)
        : !isToolsMode;
      const isDualMode = isKbMode && isToolsMode;
      const toolsUsed = Array.isArray(res.tools_used) ? res.tools_used.filter(Boolean) : [];
      const summaryBadges = [
        h("span", { class: "pill " + (isMatched ? "ok" : "muted") }, isMatched ? "Khớp quy tắc" : "Không khớp quy tắc"),
      ];
      if (isDualMode) {
        summaryBadges.push(h("span", { class: "pill ok" }, "Chế độ: KB + Công cụ (MCP)"));
        if (!isGrounded) {
          summaryBadges.push(h("span", { class: "pill warn" }, "KB thiếu → dùng MCP"));
        } else {
          summaryBadges.push(
            h("span", { class: "pill ok" }, "ĐẠT nối đất"),
            h("span", { class: "pill" }, "Độ tin cậy: " + confText),
            h("span", { class: "pill" }, "Phạm trù: " + catLabel)
          );
        }
        if (res.tool_rounds != null) {
          summaryBadges.push(h("span", { class: "pill" }, "Số vòng công cụ: " + String(res.tool_rounds)));
        }
      } else if (isToolsMode) {
        summaryBadges.push(h("span", { class: "pill ok" }, "Chế độ: Công cụ (MCP)"));
        if (res.tool_rounds != null) {
          summaryBadges.push(h("span", { class: "pill" }, "Số vòng công cụ: " + String(res.tool_rounds)));
        }
      } else {
        summaryBadges.push(
          h("span", { class: "pill " + (isGrounded ? "ok" : "bad") }, isGrounded ? "ĐẠT nối đất" : "CHƯA ĐẠT nối đất"),
          h("span", { class: "pill" }, "Độ tin cậy: " + confText),
          h("span", { class: "pill" }, "Phạm trù: " + catLabel)
        );
      }
      if (res.chi_noi_dung) {
        summaryBadges.push(h("span", { class: "pill" }, "Chỉ nội dung gắn"));
      }
      const groundingCheck = buildGroundingCheckNodes(res.kiem_can_cu);
      if (groundingCheck.badge) {
        summaryBadges.push(groundingCheck.badge);
      }
      putNodes(ctx, testOutEl,
        h("div", { class: "ai-ar-test-summary" }, summaryBadges),
        (isToolsMode && toolsUsed.length > 0)
          ? h("p", { class: "inote" }, "Công cụ đã dùng: " + toolsUsed.join(", "))
          : null,
        reasonCode ? h("p", { class: "inote" }, "Lý do: " + formatReasonLabel(reasonCode)) : null,
        groundingCheck.warnings,
        res.reply_preview ? h("div", { class: "ai-ar-reply-preview" }, h("strong", {}, "Xem trước trả lời: "), res.reply_preview) : null,
        (!isToolsMode || isDualMode) ? h("div", { class: "ai-ar-snippets" }, snippetNodes) : null);
    });

    const section4 = makeSection(ctx, "ai-ar-dryrun", "Kiểm thử nhanh nối đất",
      h("div", { class: "ai-ar-dryrun-form" },
        h("div", { class: "field" }, h("label", { for: "ai-ar-test-text" }, "Tin nhắn giả lập"), testTextIn),
        h("div", { class: "ai-ar-group-controls" },
          h("div", { class: "field" }, h("label", { for: "ai-ar-test-group" }, "Nhóm đối tượng"), testGroupSel),
          h("div", { class: "field" }, h("label", { for: "ai-ar-test-id" }, "ID (nếu kiểm tra cụ thể)"), testIdIn)),
        h("div", { class: "ai-src-actions" }, testRunBtn)),
      testOutEl);

    // ---- Section 5: Nhật ký tự gửi ----
    const sourceNameById = Object.create(null);
    for (let i = 0; i < sources.length; i++) {
      const s = sources[i];
      if (s && s.id) sourceNameById[s.id] = String((s.name && String(s.name).trim()) || (s.label && String(s.label).trim()) || s.id);
    }
    const logsRefreshBtn = h("button", { id: "ai-ar-logs-refresh", type: "button", class: "btn sm" }, "Làm mới");
    const logsClearBtn = h("button", { id: "ai-ar-logs-clear", type: "button", class: "btn sm danger" }, "Xoá nhật ký");
    const logsListEl = h("div", { id: "ai-ar-logs-list", class: "ai-log-list" });

    function renderLogs() {
      if (state.logsError) {
        putNodes(ctx, logsListEl, h("p", { class: "notice warn" }, "Không tải được nhật ký: " + state.logsError));
        return;
      }
      if (!state.logs.length) {
        putNodes(ctx, logsListEl, h("p", { class: "inote" }, "Chưa có nhật ký tự trả lời."));
        return;
      }
      const rows = state.logs.map((entry) => {
        const outInfo = formatLogOutcome(entry.outcome || entry.status, entry.da_gui_cau_cho);
        const targetText = entry.target_label || entry.thread_name || entry.sender_name || entry.thread_id || entry.sender_id || "—";
        const rawAiId = entry.ai_source_id || entry.source_id || "";
        const aiText = entry.ai_source_name || (rawAiId && sourceNameById[rawAiId]) || rawAiId || "mặc định";
        const catText = entry.routed_category_label || entry.category_label || entry.routed_category_id || entry.category_id || "—";
        const grounded = Boolean(entry.grounded);
        const isToolsEntry = Boolean(entry.dung_cong_cu);
        const isKbEntry = (hasOwn(entry, "dung_kb") && entry.dung_kb !== undefined && entry.dung_kb !== null)
          ? Boolean(entry.dung_kb)
          : !isToolsEntry;
        const isDualEntry = isKbEntry && isToolsEntry;
        const toolsUsed = Array.isArray(entry.tools_used) ? entry.tools_used.filter(Boolean) : [];
        const msgText = entry.incoming_preview || entry.message || entry.text || "";
        const replyText = entry.reply_text || entry.reply || entry.draft || "";
        const reasonText = entry.reason ? formatReasonLabel(entry.reason) : "";
        const groundingCheck = buildGroundingCheckNodes(entry.kiem_can_cu);

        let modeBadge = null;
        let modeMeta = null;
        if (isDualEntry) {
          modeBadge = h("span", { class: "pill ok" }, "KB + Công cụ MCP");
          modeMeta = h("span", {}, "Chế độ: KB + Công cụ MCP");
        } else if (isToolsEntry) {
          modeBadge = h("span", { class: "pill ok" }, "Công cụ MCP");
          modeMeta = h("span", {}, "Chế độ: Công cụ MCP");
        } else {
          modeBadge = h("span", { class: "pill " + (grounded ? "ok" : "bad") }, grounded ? "Nối đất ĐẠT" : "Nối đất CHƯA ĐẠT");
          modeMeta = h("span", {}, "Phạm trù: " + catText);
        }

        return h("div", { class: "ai-log-item" },
          h("div", { class: "ai-log-top" },
            h("strong", {}, targetText),
            h("div", { class: "ai-log-badges" },
              modeBadge,
              entry.chi_noi_dung ? h("span", { class: "pill" }, "Chỉ nội dung gắn") : null,
              groundingCheck.badge,
              h("span", { class: "pill " + outInfo.cls }, outInfo.label))),
          h("div", { class: "ai-log-meta" },
            h("span", {}, formatLogTime(entry.at || entry.timestamp || entry.created_at)),
            h("span", {}, "AI: " + aiText),
            modeMeta),
          toolsUsed.length > 0 ? h("div", { class: "ai-log-text" }, h("span", { class: "inote" }, "Công cụ đã dùng: "), toolsUsed.join(", ")) : null,
          reasonText ? h("div", { class: "ai-log-text" }, h("span", { class: "inote" }, "Lý do: "), reasonText) : null,
          groundingCheck.warnings,
          msgText ? h("div", { class: "ai-log-text" }, h("span", { class: "inote" }, "Tin đến: "), msgText) : null,
          replyText ? h("div", { class: "ai-log-text" }, h("span", { class: "inote" }, "Trả lời/Nháp: "), replyText) : null);
      });
      putNodes(ctx, logsListEl, rows);
    }

    logsRefreshBtn.addEventListener("click", async () => {
      logsRefreshBtn.disabled = true;
      try {
        await reloadLogs();
        renderLogs();
      } catch (e) {
        if (ctx.toast) ctx.toast("Không tải được nhật ký: " + String((e && e.message) || e), 4000);
      } finally {
        logsRefreshBtn.disabled = false;
      }
    });

    logsClearBtn.addEventListener("click", async () => {
      logsClearBtn.disabled = true;
      try {
        if (typeof ctx.uiConfirm === "function") {
          const ok = await ctx.uiConfirm("Xoá toàn bộ nhật ký AI tự trả lời?");
          if (!ok) return;
        }
        const res = await runConfirm("/api/ai/autoreply/logs", "DELETE", {}, "Xác nhận xoá nhật ký tự trả lời");
        if (!res) return;
        if (res.error) {
          if (ctx.toast) ctx.toast("Xoá nhật ký lỗi: " + formatErrorText(res.error), 4500);
          return;
        }
        state.logs = [];
        state.logsError = "";
        renderLogs();
        if (ctx.toast) ctx.toast("Đã xoá nhật ký tự trả lời");
      } catch (err) {
        if (ctx.toast) ctx.toast("Xoá nhật ký lỗi: " + String((err && err.message) || err || "Lỗi không rõ"), 4500);
      } finally {
        logsClearBtn.disabled = false;
      }
    });

    renderLogs();
    const section5 = makeSection(ctx, "ai-ar-logs", "Nhật ký tự gửi",
      h("div", { class: "ai-log-head-actions" }, logsRefreshBtn, logsClearBtn),
      logsListEl);

    putNodes(ctx, targetEl, section1, sectionMcp, section2, section3,
      compactRow(section4, "dryrun", "Kiểm thử nhanh nối đất", "Tin nhắn giả lập"),
      compactRow(section5, "logs", "Nhật ký tự gửi", "Lịch sử"), unsavedBar);
    return targetEl;
  }

  if (typeof window !== "undefined") {
    window.RaloAiAutoReply = {
      renderAutoReplyPanel: renderAutoReplyPanel,
      normalizeConfig: normalizeConfig,
      normalizeSpecificRule: normalizeSpecificRule,
      normalizeMcpServer: normalizeMcpServer,
      filterScopesForGroup: filterScopesForGroup,
      extractContactsFromResponse: extractContactsFromResponse,
      extractGroupThreadsFromConversations: extractGroupThreadsFromConversations,
      filterPickerEntries: filterPickerEntries,
      foldText: foldText,
      matchGroupRule: matchGroupRule,
      retrieveLocal: retrieveLocal,
      simulateIncoming: simulateIncoming,
      formatLogOutcome: formatLogOutcome,
      registerSourceAdapter: registerSourceAdapter,
      listSourceTypes: listSourceTypes,
    };
  }
})();
