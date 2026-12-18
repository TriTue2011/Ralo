"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const appJsPath = path.join(ROOT, "static", "zalo", "app.js");
const appSrc = fs.readFileSync(appJsPath, "utf8");

function createMockDom() {
  const byId = new Map();
  const docListeners = new Map();

  function toCamelAttr(name) {
    return name.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
  }

  function makeEvent(type, init = {}) {
    const ev = Object.assign({
      type,
      bubbles: true,
      cancelable: true,
      defaultPrevented: false,
      target: null,
      currentTarget: null,
      _stopped: false,
      _stoppedImmediate: false,
      preventDefault() { if (ev.cancelable) ev.defaultPrevented = true; },
      stopPropagation() { ev._stopped = true; },
      stopImmediatePropagation() { ev._stopped = true; ev._stoppedImmediate = true; },
    }, init);
    return ev;
  }

  function baseSiblingProps(node) {
    Object.defineProperties(node, {
      parentElement: {
        get() { return this.parentNode && this.parentNode.nodeType === 1 ? this.parentNode : null; },
        enumerable: true,
      },
      previousSibling: {
        get() {
          const kids = this.parentNode && this.parentNode._kids;
          if (!kids) return null;
          const idx = kids.indexOf(this);
          return idx > 0 ? kids[idx - 1] : null;
        },
        enumerable: true,
      },
      nextSibling: {
        get() {
          const kids = this.parentNode && this.parentNode._kids;
          if (!kids) return null;
          const idx = kids.indexOf(this);
          return idx >= 0 && idx + 1 < kids.length ? kids[idx + 1] : null;
        },
        enumerable: true,
      },
    });
  }

  function createTextNode(text) {
    let data = String(text ?? "");
    const node = {
      nodeType: 3,
      nodeName: "#text",
      parentNode: null,
      get data() { return data; },
      set data(v) { data = String(v ?? ""); },
      get nodeValue() { return data; },
      set nodeValue(v) { data = String(v ?? ""); },
      get textContent() { return data; },
      set textContent(v) { data = String(v ?? ""); },
      get length() { return data.length; },
      splitText(offset) {
        if (offset < 0 || offset > data.length) throw new RangeError("splitText offset out of bounds");
        const tail = createTextNode(data.slice(offset));
        data = data.slice(0, offset);
        if (node.parentNode) node.parentNode.insertBefore(tail, node.nextSibling);
        return tail;
      },
      cloneNode() { return createTextNode(data); },
      contains(target) { return target === node; },
      remove() { if (node.parentNode) node.parentNode.removeChild(node); },
    };
    baseSiblingProps(node);
    return node;
  }

  function parseSimpleCompound(part) {
    let rest = part.trim();
    if (rest === ":scope") return { isScope: true };
    const spec = { tag: "", id: "", classes: [], attrs: [] };
    rest = rest.replace(/:[a-zA-Z-]+(?:\([^)]*\))?/g, "");
    const attrRe = /\[([^\]=]+)(?:=([^\]]+))?\]/g;
    let m;
    while ((m = attrRe.exec(rest))) {
      const k = m[1].trim();
      const v = m[2] !== undefined ? m[2].trim().replace(/^["']|["']$/g, "") : null;
      spec.attrs.push([k, v]);
    }
    rest = rest.replace(attrRe, "");
    const idM = /#([a-zA-Z0-9_-]+)/.exec(rest);
    if (idM) {
      spec.id = idM[1];
      rest = rest.replace(/#[a-zA-Z0-9_-]+/, "");
    }
    const clsParts = rest.split(".");
    if (clsParts[0]) spec.tag = clsParts[0].toUpperCase();
    for (let i = 1; i < clsParts.length; i++) if (clsParts[i]) spec.classes.push(clsParts[i]);
    return spec;
  }

  function matchesCompound(el, spec) {
    if (!el || el.nodeType !== 1) return false;
    if (spec.tag && el.tagName !== spec.tag) return false;
    if (spec.id && el.id !== spec.id) return false;
    for (const c of spec.classes) if (!el.classList.contains(c)) return false;
    for (const [k, v] of spec.attrs) {
      if (!el.hasAttribute(k)) return false;
      if (v !== null && el.getAttribute(k) !== v) return false;
    }
    return true;
  }

  function tokenizeSelector(sel) {
    const tokens = [];
    let i = 0;
    const s = sel.trim();
    while (i < s.length) {
      if (/\s/.test(s[i])) {
        while (i < s.length && /\s/.test(s[i])) i++;
        if (s[i] === ">") { tokens.push(">"); i++; while (i < s.length && /\s/.test(s[i])) i++; }
        else if (tokens.length && tokens[tokens.length - 1] !== ">") tokens.push(" ");
        continue;
      }
      if (s[i] === ">") { tokens.push(">"); i++; continue; }
      const start = i;
      let bracket = 0;
      while (i < s.length) {
        if (s[i] === "[") bracket++;
        else if (s[i] === "]") bracket = Math.max(0, bracket - 1);
        else if (bracket === 0 && (/\s/.test(s[i]) || s[i] === ">")) break;
        i++;
      }
      tokens.push(parseSimpleCompound(s.slice(start, i)));
    }
    return tokens;
  }

  function matchesSelector(el, sel, scopeRoot) {
    for (const branch of String(sel).split(",")) {
      const tokens = tokenizeSelector(branch);
      if (!tokens.length) continue;
      function matchAt(node, ti) {
        const tok = tokens[ti];
        if (!node || node.nodeType !== 1) return false;
        if (tok.isScope) return node === scopeRoot && ti === 0;
        if (!matchesCompound(node, tok)) return false;
        if (ti === 0) return true;
        const comb = tokens[ti - 1];
        if (comb === ">") return matchAt(node.parentElement, ti - 2);
        let anc = node.parentElement;
        while (anc) {
          if (matchAt(anc, ti - 2)) return true;
          anc = anc.parentElement;
        }
        return false;
      }
      if (matchAt(el, tokens.length - 1)) return true;
    }
    return false;
  }

  function makeNodeContainer(tag, isFragment = false) {
    const attrs = {};
    const classes = new Set();
    const listeners = {};
    const _kids = [];
    const style = { cssText: "" };
    const dataset = {};

    const el = {
      nodeType: isFragment ? 11 : 1,
      tagName: isFragment ? "#DOCUMENT-FRAGMENT" : String(tag).toUpperCase(),
      nodeName: isFragment ? "#document-fragment" : String(tag).toUpperCase(),
      parentNode: null,
      _kids,
      childNodes: _kids,
      style,
      dataset,
      listeners,
      _attrs: attrs,
      value: "",
      checked: false,
      disabled: false,
      tabIndex: 0,
      get id() { return attrs.id || ""; },
      set id(v) {
        const prev = attrs.id;
        if (prev && byId.get(prev) === el) byId.delete(prev);
        const s = String(v ?? "");
        if (s) {
          attrs.id = s;
          const existing = byId.get(s);
          if (!existing || !existing.isConnected || el.isConnected) byId.set(s, el);
        } else {
          delete attrs.id;
        }
      },
      get children() { return _kids.filter((k) => k.nodeType === 1); },
      get firstChild() { return _kids[0] || null; },
      get lastChild() { return _kids[_kids.length - 1] || null; },
      get isConnected() {
        let cur = el;
        while (cur) {
          if (cur === document.documentElement || cur === document.body) return true;
          cur = cur.parentNode;
        }
        return false;
      },
      get isContentEditable() {
        const ce = attrs.contenteditable;
        if (ce === "false") return false;
        if (ce === "" || ce === "true") return true;
        return Boolean(el.parentElement && el.parentElement.isContentEditable);
      },
      classList: {
        add(...xs) { for (const x of xs) if (x) classes.add(x); attrs.class = Array.from(classes).join(" "); },
        remove(...xs) { for (const x of xs) classes.delete(x); attrs.class = Array.from(classes).join(" "); },
        toggle(x, f) {
          if (f === undefined) { if (classes.has(x)) classes.delete(x); else classes.add(x); }
          else if (f) classes.add(x);
          else classes.delete(x);
          attrs.class = Array.from(classes).join(" ");
          return classes.has(x);
        },
        contains(x) { return classes.has(x); },
        forEach(fn) { classes.forEach((c) => fn(c)); },
      },
      get className() { return Array.from(classes).join(" "); },
      set className(v) {
        classes.clear();
        for (const c of String(v || "").split(/\s+/).filter(Boolean)) classes.add(c);
        attrs.class = Array.from(classes).join(" ");
      },
      get hidden() { return Object.prototype.hasOwnProperty.call(attrs, "hidden") && attrs.hidden !== "false"; },
      set hidden(v) { if (v) attrs.hidden = ""; else delete attrs.hidden; },
      setAttribute(k, v) {
        const s = v === true ? "" : String(v);
        if (k === "id") { el.id = s; return; }
        attrs[k] = s;
        if (k === "class") el.className = s;
        if (k.startsWith("data-")) dataset[toCamelAttr(k)] = s;
      },
      getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null; },
      hasAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k); },
      removeAttribute(k) {
        if (k === "id") { el.id = ""; return; }
        delete attrs[k];
        if (k === "class") classes.clear();
        if (k.startsWith("data-")) delete dataset[toCamelAttr(k)];
      },
      removeChild(child) {
        const idx = _kids.indexOf(child);
        if (idx < 0) throw new Error("NotFoundError: child not in parent");
        _kids.splice(idx, 1);
        child.parentNode = null;
        return child;
      },
      insertBefore(node, ref) {
        if (!node) return node;
        if (node.nodeType === 11) {
          const moved = [...node._kids];
          for (const m of moved) el.insertBefore(m, ref);
          return node;
        }
        if (node === ref) return node;
        if (node.parentNode) node.parentNode.removeChild(node);
        const idx = ref ? _kids.indexOf(ref) : _kids.length;
        if (ref && idx < 0) throw new Error("NotFoundError: ref not in parent");
        _kids.splice(idx, 0, node);
        node.parentNode = el;
        return node;
      },
      appendChild(node) { return el.insertBefore(node, null); },
      append(...nodes) {
        for (const n of nodes) {
          if (n === undefined) continue;
          el.appendChild(n && n.nodeType ? n : createTextNode(String(n)));
        }
      },
      prepend(...nodes) {
        const ref = _kids[0] || null;
        for (const n of nodes) {
          if (n === undefined) continue;
          el.insertBefore(n && n.nodeType ? n : createTextNode(String(n)), ref);
        }
      },
      replaceChildren(...nodes) {
        while (_kids.length) el.removeChild(_kids[_kids.length - 1]);
        el.append(...nodes);
      },
      after(...nodes) {
        if (!el.parentNode) return;
        const ref = el.nextSibling;
        for (const n of nodes) {
          if (n === undefined) continue;
          el.parentNode.insertBefore(n && n.nodeType ? n : createTextNode(String(n)), ref);
        }
      },
      replaceWith(...nodes) {
        if (!el.parentNode) return;
        const p = el.parentNode;
        for (const n of nodes) {
          if (n === undefined) continue;
          p.insertBefore(n && n.nodeType ? n : createTextNode(String(n)), el);
        }
        p.removeChild(el);
      },
      remove() { if (el.parentNode) el.parentNode.removeChild(el); },
      cloneNode(deep = false) {
        const copy = makeNodeContainer(tag, isFragment);
        for (const [k, v] of Object.entries(attrs)) {
          if (k === "id") copy.setAttribute("id", v);
          else copy.setAttribute(k, v);
        }
        if (style.cssText) copy.style.cssText = style.cssText;
        if (deep) {
          for (const k of _kids) copy.appendChild(k.cloneNode(true));
        }
        return copy;
      },
      contains(target) {
        let cur = target;
        while (cur) {
          if (cur === el) return true;
          cur = cur.parentNode;
        }
        return false;
      },
      get textContent() {
        return _kids.map((k) => (k.nodeType === 3 ? k.data : (k.textContent || ""))).join("");
      },
      set textContent(v) {
        while (_kids.length) el.removeChild(_kids[_kids.length - 1]);
        const s = String(v ?? "");
        if (s !== "") el.appendChild(createTextNode(s));
      },
      get innerHTML() { return ""; },
      set innerHTML(_) {},
      querySelector(sel) { return el.querySelectorAll(sel)[0] || null; },
      querySelectorAll(sel) {
        const out = [];
        function walk(node) {
          for (const c of node._kids) {
            if (c.nodeType !== 1) continue;
            if (matchesSelector(c, sel, el)) out.push(c);
            walk(c);
          }
        }
        walk(el);
        return out;
      },
      closest(sel) {
        let cur = el;
        while (cur && cur.nodeType === 1) {
          if (matchesSelector(cur, sel, el)) return cur;
          cur = cur.parentElement;
        }
        return null;
      },
      addEventListener(type, fn) { (listeners[type] = listeners[type] || []).push(fn); },
      removeEventListener(type, fn) { listeners[type] = (listeners[type] || []).filter((f) => f !== fn); },
      dispatchEvent(evOrType) {
        const ev = typeof evOrType === "string" ? makeEvent(evOrType) : evOrType;
        if (!ev.target) ev.target = el;
        let cur = el;
        while (cur) {
          const list = (cur.listeners && cur.listeners[ev.type]) ? [...cur.listeners[ev.type]] : [];
          for (const fn of list) {
            ev.currentTarget = cur;
            fn.call(cur, ev);
            if (ev._stoppedImmediate) break;
          }
          if (ev._stopped || !ev.bubbles) break;
          cur = cur.parentNode || null;
        }
        return !ev.defaultPrevented;
      },
      focus() { document.activeElement = el; },
      blur() { if (document.activeElement === el) document.activeElement = document.body; },
      scrollIntoView() {},
      get scrollHeight() { return 0; },
      get scrollTop() { return 0; },
      set scrollTop(_) {},
      get clientHeight() { return 0; },
    };

    baseSiblingProps(el);
    for (const k of ["src", "href", "poster", "preload", "alt", "loading", "download", "target", "rel", "type", "name", "referrerpolicy", "color"]) {
      Object.defineProperty(el, k, {
        get() { return attrs[k]; },
        set(v) { attrs[k] = String(v); },
        enumerable: true,
        configurable: true,
      });
    }
    return el;
  }

  function createElement(tag) { return makeNodeContainer(tag, false); }
  function createDocumentFragment() { return makeNodeContainer("#fragment", true); }

  function pathToRoot(node) {
    const chain = [];
    let cur = node;
    while (cur) {
      chain.unshift(cur);
      cur = cur.parentNode;
    }
    return chain;
  }

  function comparePoint(c1, o1, c2, o2) {
    if (c1 === c2) return o1 === o2 ? 0 : (o1 < o2 ? -1 : 1);
    const p1 = pathToRoot(c1);
    const p2 = pathToRoot(c2);
    if (p1[0] !== p2[0]) return 0;
    const minLen = Math.min(p1.length, p2.length);
    let lcaIdx = 0;
    while (lcaIdx + 1 < minLen && p1[lcaIdx + 1] === p2[lcaIdx + 1]) lcaIdx++;
    const lca = p1[lcaIdx];
    if (lca === c1) {
      const childIdx = lca._kids.indexOf(p2[lcaIdx + 1]);
      return o1 <= childIdx ? -1 : 1;
    }
    if (lca === c2) {
      const childIdx = lca._kids.indexOf(p1[lcaIdx + 1]);
      return childIdx < o2 ? -1 : 1;
    }
    const i1 = lca._kids.indexOf(p1[lcaIdx + 1]);
    const i2 = lca._kids.indexOf(p2[lcaIdx + 1]);
    return i1 < i2 ? -1 : 1;
  }

  function collectSubtreeTextNodes(root, out = []) {
    if (root.nodeType === 3) { out.push(root); return out; }
    for (const c of root._kids || []) collectSubtreeTextNodes(c, out);
    return out;
  }

  function createRange() {
    const r = {
      startContainer: document,
      startOffset: 0,
      endContainer: document,
      endOffset: 0,
      get collapsed() {
        return r.startContainer === r.endContainer && r.startOffset === r.endOffset;
      },
      get commonAncestorContainer() {
        const p1 = pathToRoot(r.startContainer);
        const p2 = pathToRoot(r.endContainer);
        let lca = p1[0] || null;
        for (let i = 0; i < Math.min(p1.length, p2.length); i++) {
          if (p1[i] === p2[i]) lca = p1[i];
          else break;
        }
        return lca;
      },
      setStart(node, offset) { r.startContainer = node; r.startOffset = offset; },
      setEnd(node, offset) { r.endContainer = node; r.endOffset = offset; },
      setStartBefore(node) { r.setStart(node.parentNode, node.parentNode._kids.indexOf(node)); },
      setStartAfter(node) { r.setStart(node.parentNode, node.parentNode._kids.indexOf(node) + 1); },
      setEndBefore(node) { r.setEnd(node.parentNode, node.parentNode._kids.indexOf(node)); },
      setEndAfter(node) { r.setEnd(node.parentNode, node.parentNode._kids.indexOf(node) + 1); },
      selectNodeContents(node) {
        r.setStart(node, 0);
        r.setEnd(node, node.nodeType === 3 ? node.length : node._kids.length);
      },
      collapse(toStart = false) {
        if (toStart) { r.endContainer = r.startContainer; r.endOffset = r.startOffset; }
        else { r.startContainer = r.endContainer; r.startOffset = r.endOffset; }
      },
      cloneRange() {
        const c = createRange();
        c.startContainer = r.startContainer;
        c.startOffset = r.startOffset;
        c.endContainer = r.endContainer;
        c.endOffset = r.endOffset;
        return c;
      },
      intersectsNode(node) {
        if (!node || !node.parentNode) return false;
        const idx = node.parentNode._kids.indexOf(node);
        const cmp1 = comparePoint(r.startContainer, r.startOffset, node.parentNode, idx + 1);
        const cmp2 = comparePoint(r.endContainer, r.endOffset, node.parentNode, idx);
        return cmp1 < 0 && cmp2 > 0;
      },
      insertNode(node) {
        if (r.startContainer.nodeType === 3) {
          const tn = r.startContainer;
          const parent = tn.parentNode;
          if (!parent) return;
          if (r.startOffset === 0) parent.insertBefore(node, tn);
          else if (r.startOffset >= tn.length) parent.insertBefore(node, tn.nextSibling);
          else {
            const tail = tn.splitText(r.startOffset);
            parent.insertBefore(node, tail);
          }
        } else {
          const ref = r.startContainer._kids[r.startOffset] || null;
          r.startContainer.insertBefore(node, ref);
        }
      },
      _removeOrExtract(extract) {
        const frag = extract ? createDocumentFragment() : null;
        if (r.collapsed) return frag;
        if (r.startContainer === r.endContainer) {
          if (r.startContainer.nodeType === 3) {
            const tn = r.startContainer;
            const removed = tn.data.slice(r.startOffset, r.endOffset);
            tn.data = tn.data.slice(0, r.startOffset) + tn.data.slice(r.endOffset);
            if (frag) frag.appendChild(createTextNode(removed));
            r.collapse(true);
            return frag;
          }
          const el = r.startContainer;
          const count = r.endOffset - r.startOffset;
          for (let i = 0; i < count; i++) {
            const ch = el._kids[r.startOffset];
            el.removeChild(ch);
            if (frag) frag.appendChild(ch);
          }
          r.collapse(true);
          return frag;
        }
        const lca = r.commonAncestorContainer;
        const pStart = pathToRoot(r.startContainer);
        const pEnd = pathToRoot(r.endContainer);
        const lcaIdx = pStart.indexOf(lca);
        const startChild = pStart[lcaIdx + 1] || null;
        const endChild = pEnd[lcaIdx + 1] || null;
        const startIdxInLca = startChild ? lca._kids.indexOf(startChild) : r.startOffset;
        const endIdxInLca = endChild ? lca._kids.indexOf(endChild) : r.endOffset;
        const middle = [];
        for (let i = startChild ? startIdxInLca + 1 : startIdxInLca; i < endIdxInLca; i++) {
          middle.push(lca._kids[i]);
        }
        let caretIdx = startIdxInLca;
        if (startChild) {
          if (startChild.nodeType === 3) {
            const removed = startChild.data.slice(r.startOffset);
            startChild.data = startChild.data.slice(0, r.startOffset);
            if (frag) frag.appendChild(createTextNode(removed));
            if (startChild.length === 0) startChild.remove();
            else caretIdx = lca._kids.indexOf(startChild) + 1;
          }
        }
        for (const m of middle) {
          lca.removeChild(m);
          if (frag) frag.appendChild(m);
        }
        if (endChild && endChild.nodeType === 3) {
          const removed = endChild.data.slice(0, r.endOffset);
          endChild.data = endChild.data.slice(r.endOffset);
          if (frag) frag.appendChild(createTextNode(removed));
          if (endChild.length === 0) endChild.remove();
        }
        r.setStart(lca, Math.min(caretIdx, lca._kids.length));
        r.collapse(true);
        return frag;
      },
      deleteContents() { r._removeOrExtract(false); },
      extractContents() { return r._removeOrExtract(true); },
      toString() {
        if (r.collapsed) return "";
        const lca = r.commonAncestorContainer;
        if (!lca) return "";
        const texts = collectSubtreeTextNodes(lca);
        let out = "";
        for (const tn of texts) {
          if (tn === r.startContainer && tn === r.endContainer) {
            out += tn.data.slice(r.startOffset, r.endOffset);
          } else if (tn === r.startContainer) {
            out += tn.data.slice(r.startOffset);
          } else if (tn === r.endContainer) {
            out += tn.data.slice(0, r.endOffset);
          } else if (
            comparePoint(tn, 0, r.startContainer, r.startOffset) >= 0 &&
            comparePoint(tn, tn.length, r.endContainer, r.endOffset) <= 0
          ) {
            out += tn.data;
          }
        }
        return out;
      },
    };
    return r;
  }

  let selRanges = [];
  const selection = {
    get rangeCount() { return selRanges.length; },
    get isCollapsed() { return !selRanges.length || selRanges[0].collapsed; },
    get anchorNode() { return selRanges[0] ? selRanges[0].startContainer : null; },
    get anchorOffset() { return selRanges[0] ? selRanges[0].startOffset : 0; },
    get focusNode() { return selRanges[0] ? selRanges[0].endContainer : null; },
    get focusOffset() { return selRanges[0] ? selRanges[0].endOffset : 0; },
    getRangeAt(i) {
      if (i < 0 || i >= selRanges.length) throw new RangeError("IndexSizeError");
      return selRanges[i];
    },
    removeAllRanges() { selRanges = []; },
    addRange(r) { selRanges = [r]; },
    collapse(node, offset = 0) {
      const r = createRange();
      r.setStart(node, offset);
      r.collapse(true);
      selRanges = [r];
    },
  };

  function execCommand(cmd, _showUI, value) {
    if (cmd !== "insertText") return false;
    if (!selection.rangeCount) return false;
    const r = selection.getRangeAt(0);
    if (!r.collapsed) r.deleteContents();
    const str = String(value ?? "");
    if (r.startContainer.nodeType === 3) {
      const tn = r.startContainer;
      const off = r.startOffset;
      tn.data = tn.data.slice(0, off) + str + tn.data.slice(off);
      r.setStart(tn, off + str.length);
      r.collapse(true);
    } else {
      const sc = r.startContainer;
      const so = r.startOffset;
      const prev = so > 0 ? sc._kids[so - 1] : null;
      if (prev && prev.nodeType === 3) {
        const off = prev.length;
        prev.data = prev.data + str;
        r.setStart(prev, off + str.length);
        r.collapse(true);
      } else {
        const tn = createTextNode(str);
        r.insertNode(tn);
        r.setStart(tn, str.length);
        r.collapse(true);
      }
    }
    selection.removeAllRanges();
    selection.addRange(r);
    return true;
  }

  const htmlEl = createElement("html");
  const bodyEl = createElement("body");
  htmlEl.appendChild(bodyEl);

  const appEl = createElement("div"); appEl.id = "app";
  const mainPane = createElement("div"); mainPane.id = "mainpane";
  const paneChat = createElement("div"); paneChat.id = "pane-chat";
  const chatHead = createElement("div"); chatHead.className = "head";
  const chatAv = createElement("div"); chatAv.id = "chat-av";
  const chatName = createElement("div"); chatName.id = "chat-name";
  const chatSub = createElement("div"); chatSub.id = "chat-sub";
  const chatNotice = createElement("div"); chatNotice.id = "chat-notice"; chatNotice.hidden = true;
  chatHead.append(chatAv, chatName, chatSub);
  const msgsEl = createElement("div"); msgsEl.id = "msgs";
  const composerEl = createElement("div"); composerEl.id = "composer";
  const cinputEl = createElement("div"); cinputEl.className = "cinput";
  const msgInEl = createElement("div"); msgInEl.id = "msg-in"; msgInEl.className = "msg-in is-empty"; msgInEl.setAttribute("contenteditable", "true");
  const btnSend = createElement("button"); btnSend.id = "btn-send"; btnSend.hidden = true;
  const btnLike = createElement("button"); btnLike.id = "btn-like";
  cinputEl.append(msgInEl, btnSend, btnLike);
  composerEl.appendChild(cinputEl);
  paneChat.append(chatHead, chatNotice, msgsEl, composerEl);
  mainPane.appendChild(paneChat);

  const qWrapOuter = createElement("div");
  const qWrapInner = createElement("div");
  const qInput = createElement("input"); qInput.id = "q";
  qWrapInner.appendChild(qInput);
  qWrapOuter.appendChild(qWrapInner);
  appEl.append(qWrapOuter, mainPane);
  bodyEl.appendChild(appEl);

  for (const id of [
    "me-btn", "btn-cog", "chat-back", "btn-reload", "btn-font", "btn-call", "btn-video",
    "btn-info", "btn-thread-svc", "btn-attach", "btn-img", "file-in", "img-in", "btn-sticker",
    "btn-rec", "btn-emoji", "qr-again", "qr-back", "btn-more", "list", "list-foot", "info", "qr",
    "emoji", "stickers", "attach-tray", "toast", "dot-chats",
  ]) {
    const el = createElement(id === "file-in" || id === "img-in" ? "input" : "div");
    el.id = id;
    if (id === "emoji" || id === "stickers" || id === "qr" || id === "attach-tray" || id === "toast") el.hidden = true;
    appEl.appendChild(el);
  }

  const document = {
    documentElement: htmlEl,
    body: bodyEl,
    activeElement: bodyEl,
    title: "",
    cookie: "",
    hidden: false,
    createTextNode,
    createElement,
    createDocumentFragment,
    createElementNS: (_ns, tag) => createElement(tag),
    createRange,
    createTreeWalker(root, whatToShow = 0xffffffff) {
      const list = [];
      (function walk(n) {
        for (const c of n._kids || []) {
          if (
            (whatToShow === 0xffffffff) ||
            (c.nodeType === 3 && (whatToShow & 4)) ||
            (c.nodeType === 1 && (whatToShow & 1))
          ) list.push(c);
          walk(c);
        }
      })(root);
      let idx = -1;
      return {
        nextNode() {
          idx++;
          return idx < list.length ? list[idx] : null;
        },
      };
    },
    getElementById(id) {
      const key = String(id);
      if (byId.has(key)) return byId.get(key);
      const lazy = createElement("div");
      lazy.id = key;
      return lazy;
    },
    querySelector(sel) { return htmlEl.querySelector(sel); },
    querySelectorAll(sel) { return htmlEl.querySelectorAll(sel); },
    execCommand,
    addEventListener(type, fn) { (docListeners.set(type, docListeners.get(type) || []), docListeners.get(type).push(fn)); },
    removeEventListener(type, fn) {
      if (!docListeners.has(type)) return;
      docListeners.set(type, docListeners.get(type).filter((f) => f !== fn));
    },
    dispatchEvent(evOrType) {
      const ev = typeof evOrType === "string" ? makeEvent(evOrType) : evOrType;
      for (const fn of [...(docListeners.get(ev.type) || [])]) {
        ev.currentTarget = document;
        fn.call(document, ev);
      }
      return !ev.defaultPrevented;
    },
  };

  return { document, selection, makeEvent };
}

function createSandbox(options = {}) {
  const { document, selection, makeEvent } = createMockDom();
  let hookData = null;
  const fetchCalls = [];
  const apiCalls = [];

  class FakeImage {
    constructor() { this.naturalWidth = 640; this.naturalHeight = 480; }
  }

  const sandbox = {
    console,
    Math,
    Date,
    JSON,
    Object,
    Array,
    Map,
    Set,
    WeakMap,
    RegExp,
    Number,
    String,
    Boolean,
    Promise,
    Error,
    TypeError,
    RangeError,
    parseInt,
    parseFloat,
    isNaN,
    isFinite,
    encodeURIComponent,
    decodeURIComponent,
    CSS: { escape: (s) => String(s) },
    setTimeout: () => 1,
    clearTimeout: () => {},
    setInterval: () => 1,
    clearInterval: () => {},
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 1,
    Node: { ELEMENT_NODE: 1, TEXT_NODE: 3, DOCUMENT_FRAGMENT_NODE: 11 },
    NodeFilter: { SHOW_TEXT: 4, SHOW_ELEMENT: 1, SHOW_ALL: 0xffffffff },
    addEventListener() {},
    removeEventListener() {},
    dispatchEvent() { return true; },
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    getSelection: () => selection,
    document,
    window: null,
    Image: FakeImage,
    AbortController,
    MutationObserver: class { observe() {} disconnect() {} takeRecords() { return []; } },
    ResizeObserver: class { observe() {} disconnect() {} unobserve() {} },
    IntersectionObserver: class { observe() {} disconnect() {} unobserve() {} },
    Audio: class { play() { return Promise.resolve(); } pause() {} },
    EventSource: class { addEventListener() {} removeEventListener() {} close() {} },
    FormData: class { append() {} },
    File: class {},
    Blob: class {},
    URL: Object.assign(function FakeURL(u, b) { return new URL(u, b || "http://localhost:8095"); }, {
      createObjectURL: () => "blob:mock",
      revokeObjectURL: () => {},
    }),
    fetch: async (url, init = {}) => {
      const sUrl = String(url);
      const method = String(init.method || "GET").toUpperCase();
      let body = null;
      try { body = typeof init.body === "string" ? JSON.parse(init.body) : null; } catch (_) { body = init.body; }
      apiCalls.push({ url: sUrl, method, body });
      if (method === "POST" && (/\/api\/thread\/[^/]+\/send(?:\?|$)/.test(sUrl) || /\/api\/svc\/quote_message(?:\?|$)/.test(sUrl))) {
        fetchCalls.push({ url: sUrl, method, body });
        if (typeof options.onSend === "function") {
          const custom = await options.onSend({ url: sUrl, method, body, callIndex: fetchCalls.length - 1 });
          if (custom && typeof custom === "object") {
            const payload = custom.body !== undefined ? custom.body : custom;
            const status = custom.status || (payload && payload.error ? 502 : 200);
            return { ok: status >= 200 && status < 300, status, json: async () => payload, text: async () => JSON.stringify(payload) };
          }
        }
      }
      if (typeof options.onApi === "function") {
        const custom = await options.onApi(sUrl, { method, body });
        if (custom && typeof custom === "object") {
          return { ok: true, status: 200, json: async () => custom, text: async () => JSON.stringify(custom) };
        }
      }
      if (sUrl.includes("/api/thread/") && method === "GET") {
        return { ok: true, status: 200, json: async () => ({ messages: [] }), text: async () => '{"messages":[]}' };
      }
      return { ok: true, status: 200, json: async () => ({ ok: true }), text: async () => '{"ok":true}' };
    },
    localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    sessionStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    location: { href: "http://localhost:8095/", origin: "http://localhost:8095", search: "", pathname: "/", hash: "" },
    navigator: { userAgent: "NodeTest", mediaDevices: null, clipboard: { writeText: async () => {} } },
    performance: { now: () => Date.now() },
    open() {},
    close() {},
    confirm: () => true,
    alert() {},
    prompt: () => "",
    __ZALO_TEST_HOOK__: (data) => { hookData = data; },
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;

  vm.createContext(sandbox);
  vm.runInContext(appSrc, sandbox, { filename: appJsPath });

  return { sandbox, hook: hookData, document, selection, makeEvent, fetchCalls, apiCalls };
}

function setupGroup(env, members) {
  const { hook, document, selection } = env;
  hook.S.uid = "me";
  hook.S.me = { id: "me", name: "Tôi", avatar: "" };
  hook.S.cur = {
    id: "g1",
    type: "group",
    name: "Nhóm kiểm thử",
    members: members || [
      { id: "u-dung", name: "Dũng" },
      { id: "u-an", name: "An" },
      { id: "me", name: "Tôi" },
    ],
    member_ids: (members || [{ id: "u-dung" }, { id: "u-an" }, { id: "me" }]).map((m) => m.id),
    top_members: [],
  };
  hook.S.replyTo = null;
  hook.S.mentions = [];
  hook.S.mentionIdx = 0;
  hook.clearComposer();
  const ed = document.getElementById("msg-in");
  ed.focus();
  selection.collapse(ed, 0);
  return ed;
}

function typeText(env, ed, text) {
  env.document.execCommand("insertText", false, text);
  ed.dispatchEvent(env.makeEvent("input", { data: text, inputType: "insertText" }));
}

function plainJson(v) {
  return JSON.parse(JSON.stringify(v));
}

function assertChip(chip, uid, label) {
  assert.ok(chip && chip.nodeType === 1 && chip.tagName === "SPAN", "expected <span> chip");
  assert.ok(chip.classList.contains("mention-tag"), "chip must have class mention-tag");
  assert.equal(chip.getAttribute("contenteditable"), "false");
  assert.equal(chip.getAttribute("data-uid"), uid);
  assert.equal(chip.textContent, label);
}

// =============================================================================
// 1. autoMentions: diacritics, case, boundary, NFD/NFC UTF-16 offsets
// =============================================================================

test("1. autoMentions: exact Vietnamese diacritics, case-insensitive, word boundaries, and NFD->NFC UTF-16 pos/len", () => {
  const env = createSandbox();
  const { hook } = env;
  setupGroup(env, [
    { id: "u-dung", name: "Dũng" },
    { id: "me", name: "Tôi" },
  ]);

  // Manual @Dũng để em test tiếp
  const t1 = "@Dũng để em test tiếp";
  const m1 = hook.autoMentions(t1, []);
  assert.deepEqual(plainJson(m1), [{ uid: "u-dung", name: "Dũng", pos: 0, len: 5 }]);
  assert.equal(t1.slice(m1[0].pos, m1[0].pos + m1[0].len), "@Dũng");

  // Lowercase @dũng
  const t2 = "@dũng xem giúp";
  const m2 = hook.autoMentions(t2, []);
  assert.deepEqual(plainJson(m2), [{ uid: "u-dung", name: "Dũng", pos: 0, len: 5 }]);
  assert.equal(t2.slice(m2[0].pos, m2[0].pos + m2[0].len), "@dũng");

  // Missing diacritic @Dung and wrong diacritic @Dùng must NOT match Dũng
  assert.deepEqual(plainJson(hook.autoMentions("@Dung ơi", [])), []);
  assert.deepEqual(plainJson(hook.autoMentions("@Dùng ơi", [])), []);

  // Partial prefix @Dũ and attached word char @Dũnger must NOT match
  assert.deepEqual(plainJson(hook.autoMentions("@Dũ ơi", [])), []);
  assert.deepEqual(plainJson(hook.autoMentions("@Dũnger ơi", [])), []);

  // NFD @Du\u0303ng ơi matches NFC Dũng with exact UTF-16 pos/len in original string
  const tNfd = "@Du\u0303ng ơi";
  const mNfd = hook.autoMentions(tNfd, []);
  assert.deepEqual(plainJson(mNfd), [{ uid: "u-dung", name: "Dũng", pos: 0, len: 6 }]);
  assert.equal(tNfd.slice(mNfd[0].pos, mNfd[0].pos + mNfd[0].len), "@Du\u0303ng");

  // NFD mid-string also preserves exact UTF-16 pos/len
  const tNfdMid = "chào @Du\u0303ng nhé";
  const mNfdMid = hook.autoMentions(tNfdMid, []);
  assert.deepEqual(plainJson(mNfdMid), [{ uid: "u-dung", name: "Dũng", pos: 5, len: 6 }]);
  assert.equal(tNfdMid.slice(mNfdMid[0].pos, mNfdMid[0].pos + mNfdMid[0].len), "@Du\u0303ng");
});

// =============================================================================
// 2. autoMentions: zaloName / dName fallback & isRealName placeholder filtering
// =============================================================================

test("2. autoMentions: matches exact full zaloName / dName when displayName differs, and skips placeholder names when isRealName is false", () => {
  // Part A: Full VM integration — placeholder-only names are skipped; zaloName/dName resolve when raw.name is placeholder
  const env = createSandbox();
  const { hook } = env;
  setupGroup(env, [
    { id: "u-zalo", name: "Người dùng Ralo", zaloName: "Trần Văn Zalo" },
    { id: "u-dname", name: "Thành viên nhóm", dName: "Lê Thị DName" },
    { id: "u-ph1", name: "Người dùng Ralo" },
    { id: "u-ph2", name: "Thành viên nhóm" },
    { id: "u-ph3", name: "u-ph3" },
    { id: "u-ph4", name: "Tôi" },
  ]);

  assert.deepEqual(
    plainJson(hook.autoMentions("@Người dùng Ralo @Thành viên nhóm @u-ph3 @Tôi @Người lạ", [])),
    [],
    "placeholder names where isRealName returns false must be skipped"
  );

  const vmRes = hook.autoMentions("@Trần Văn Zalo và @Lê Thị DName", []);
  assert.deepEqual(plainJson(vmRes), [
    { uid: "u-zalo", name: "Trần Văn Zalo", pos: 0, len: 14 },
    { uid: "u-dname", name: "Lê Thị DName", pos: 18, len: 13 },
  ]);

  // Part B: Direct autoMentions check where displayName() explicitly returns a different alias while m.zaloName / m.dName are present
  const body = appSrc.slice(appSrc.indexOf("function autoMentions("), appSrc.indexOf("function pickMention("));
  const members = [
    { id: "u-z", name: "Tên Biệt Danh Z", zaloName: "Trần Văn Zalo" },
    { id: "u-d", name: "Tên Biệt Danh D", dName: "Lê Thị DName" },
    { id: "u-ph", name: "Người dùng Ralo", zaloName: "Người dùng Ralo" },
  ];
  const fakeDisplayName = (m) => {
    if (m.id === "u-z") return "Biệt Danh Khác Z";
    if (m.id === "u-d") return "Biệt Danh Khác D";
    return "Người dùng Ralo";
  };
  const fakeIsRealName = (v, id) => {
    const s = String(v == null ? "" : v).trim();
    return Boolean(s && s !== String(id || "") && s !== "Người dùng Ralo");
  };
  const directAutoMentions = new Function(
    "groupMembers",
    "displayName",
    "isRealName",
    body + "; return autoMentions;"
  )(() => members, fakeDisplayName, fakeIsRealName);

  const resZaloDname = directAutoMentions("@Trần Văn Zalo và @Lê Thị DName", []);
  assert.deepEqual(resZaloDname, [
    { uid: "u-z", name: "Trần Văn Zalo", pos: 0, len: 14 },
    { uid: "u-d", name: "Lê Thị DName", pos: 18, len: 13 },
  ]);
  assert.deepEqual(directAutoMentions("@Người dùng Ralo", []), []);
});

// =============================================================================
// 3. sendText: sends both DOM chipMentions and extra non-chip S.mentions (keep)
// =============================================================================

test("3. sendText: sends both DOM chipMentions (@An) and extra non-chip S.mentions (@Bình) in POST /api/thread/.../send", async () => {
  const env = createSandbox();
  const { hook, document, fetchCalls } = env;
  // Only An is in groupMembers so @Bình stays plain text (not converted to a DOM chip)
  const ed = setupGroup(env, [
    { id: "u-an", name: "An" },
    { id: "me", name: "Tôi" },
  ]);

  ed.appendChild(hook.createMentionTag("u-an", "An"));
  ed.appendChild(document.createTextNode(" và @Bình nhé"));
  hook.syncMentionsFromEditor(ed);
  // Add extra non-chip S.mentions entry for @Bình
  hook.S.mentions.push({ uid: "u-binh", name: "Bình" });

  await hook.sendText();

  assert.equal(fetchCalls.length, 1);
  assert.match(fetchCalls[0].url, /^\/api\/thread\/g1\/send(?:\?|$)/);
  assert.equal(fetchCalls[0].method, "POST");
  assert.equal(fetchCalls[0].body.message, "@An và @Bình nhé");
  assert.deepEqual(fetchCalls[0].body.mentions, [
    { uid: "u-an", name: "An", pos: 0, len: 3 },
    { uid: "u-binh", name: "Bình", pos: 7, len: 5 },
  ]);
  assert.equal(fetchCalls[0].body.message.slice(0, 3), "@An");
  assert.equal(fetchCalls[0].body.message.slice(7, 12), "@Bình");
});

// =============================================================================
// 4. sendReply: passes mentions in POST /api/svc/quote_message
// =============================================================================

test("4. sendReply: passes mentions in POST /api/svc/quote_message", async () => {
  const env = createSandbox();
  const { hook, document, fetchCalls } = env;
  const ed = setupGroup(env, [
    { id: "u-an", name: "An" },
    { id: "u-binh", name: "Bình" },
    { id: "me", name: "Tôi" },
  ]);

  const targetMsg = {
    id: "m-quote-1",
    sender_id: "u-an",
    sender_name: "An",
    text: "tin nhắn gốc",
    raw: { cliMsgId: "cli-q1", uidFrom: "u-an", ts: 1700000123 },
  };

  // Direct sendReply call with mentions
  const directMents = [{ uid: "u-an", name: "An", pos: 0, len: 3 }];
  const ok = await hook.sendReply("@An xem giúp nhé", targetMsg, directMents);
  assert.equal(ok, true);
  assert.equal(fetchCalls.length, 1);
  assert.match(fetchCalls[0].url, /^\/api\/svc\/quote_message(?:\?|$)/);
  assert.equal(fetchCalls[0].method, "POST");
  assert.equal(fetchCalls[0].body.thread_id, "g1");
  assert.equal(fetchCalls[0].body.type, "group");
  assert.equal(fetchCalls[0].body.text, "@An xem giúp nhé");
  assert.deepEqual(fetchCalls[0].body.mentions, directMents);

  // Also via setReply + sendText flow
  hook.setReply(targetMsg);
  ed.appendChild(document.createTextNode("nhờ @Bình"));
  await hook.sendText();

  assert.equal(fetchCalls.length, 2);
  assert.match(fetchCalls[1].url, /^\/api\/svc\/quote_message(?:\?|$)/);
  assert.equal(fetchCalls[1].body.text, "@An nhờ @Bình");
  assert.deepEqual(fetchCalls[1].body.mentions, [
    { uid: "u-an", name: "An", pos: 0, len: 3 },
    { uid: "u-binh", name: "Bình", pos: 8, len: 5 },
  ]);
});

// =============================================================================
// 5. loadContacts: preserves S.cur.member_ids and S.cur.members when refreshed group has []
// =============================================================================

test("5. loadContacts: preserves existing S.cur.member_ids and S.cur.members when refreshed group from /api/contacts has []", async () => {
  const existingMembers = [
    { id: "u1", name: "An" },
    { id: "u2", name: "Bình" },
  ];
  const existingMemberIds = ["u1", "u2"];

  let nextGroupsPayload = [
    {
      id: "g1",
      name: "Nhóm đã làm mới",
      avatar: "",
      members: [],
      member_ids: [],
      top_members: [],
      member_count: 2,
    },
    {
      id: "g2",
      name: "Nhóm khác",
      avatar: "",
      members: [],
      member_ids: [],
      top_members: [],
      member_count: 1,
    },
  ];

  const env = createSandbox({
    onApi: async (url) => {
      if (url.startsWith("/api/contacts")) {
        return {
          friends: { rows: [] },
          groups: { rows: nextGroupsPayload },
        };
      }
      return null;
    },
  });
  const { hook } = env;
  hook.S.uid = "me";
  hook.S.cur = {
    id: "g1",
    type: "group",
    name: "Nhóm ban đầu",
    avatar: "av-old",
    member_ids: existingMemberIds,
    members: existingMembers,
    top_members: [],
  };
  hook.S.conv = {
    "group|g1": { thread_type: "group", thread_id: "g1", name: "Nhóm đã làm mới" },
    "group|g2": { thread_type: "group", thread_id: "g2", name: "Nhóm khác" },
  };

  await hook.loadContacts(true);

  assert.equal(hook.S.cur.id, "g1");
  assert.equal(hook.S.cur.name, "Nhóm đã làm mới");
  assert.deepEqual(plainJson(hook.S.cur.member_ids), existingMemberIds);
  assert.deepEqual(plainJson(hook.S.cur.members), existingMembers);

  const g1InGroups = hook.S.groups.find((g) => String(g.id) === "g1");
  assert.ok(g1InGroups, "S.groups phải có g1");
  assert.deepEqual(plainJson(g1InGroups.member_ids), existingMemberIds, "S.groups[g1].member_ids phải được giữ lại");
  assert.deepEqual(plainJson(g1InGroups.members), existingMembers, "S.groups[g1].members phải được giữ lại");

  // Chuyển sang g2 rồi mở lại g1 qua convRow -> autoMentions vẫn nhận diện @An
  hook.openThread(hook.convRow(hook.S.conv["group|g2"]));
  hook.openThread(hook.convRow(hook.S.conv["group|g1"]));
  assert.deepEqual(plainJson(hook.autoMentions("@An ơi", [])), [
    { uid: "u1", name: "An", pos: 0, len: 3 },
  ]);

  // When refreshed group provides non-empty arrays, they replace the old ones
  nextGroupsPayload = [
    {
      id: "g1",
      name: "Nhóm mới nữa",
      avatar: "av-new",
      members: [{ id: "u3", name: "Chi" }],
      member_ids: ["u3"],
      top_members: [],
      member_count: 1,
    },
  ];
  await hook.loadContacts(true);
  assert.deepEqual(plainJson(hook.S.cur.member_ids), ["u3"]);
  assert.deepEqual(plainJson(hook.S.cur.members), [{ id: "u3", name: "Chi" }]);
});

// =============================================================================
// 6. #mentions keyboard navigation (ArrowDown / ArrowUp / Enter / Tab / Escape)
// =============================================================================

test("6. #mentions keyboard navigation: ArrowDown/ArrowUp move active selection, Enter/Tab pick mention instead of sendText(), Escape hides #mentions", () => {
  const env = createSandbox();
  const { hook, document, makeEvent, fetchCalls } = env;
  const ed = setupGroup(env, [
    { id: "u1", name: "An" },
    { id: "u2", name: "Bình" },
    { id: "u3", name: "Chi" },
    { id: "me", name: "Tôi" },
  ]);
  const box = document.getElementById("mentions");

  const activeIndexOf = () => {
    const btns = box.querySelectorAll("button");
    return btns.findIndex((b) => b.classList.contains("is-active") && b.getAttribute("aria-selected") === "true");
  };

  // Open #mentions with '@' -> items: [All, An, Bình, Chi]
  typeText(env, ed, "@");
  assert.equal(box.hidden, false, "#mentions must open on '@'");
  assert.equal(box.querySelectorAll("button").length, 4);
  assert.equal(activeIndexOf(), 0, "initial active item must be index 0 (All)");

  // ArrowDown moves active selection to 1 (An) then 2 (Bình)
  const evDown1 = makeEvent("keydown", { key: "ArrowDown" });
  ed.dispatchEvent(evDown1);
  assert.equal(evDown1.defaultPrevented, true);
  assert.equal(hook.S.mentionIdx, 1);
  assert.equal(activeIndexOf(), 1);

  const evDown2 = makeEvent("keydown", { key: "ArrowDown" });
  ed.dispatchEvent(evDown2);
  assert.equal(evDown2.defaultPrevented, true);
  assert.equal(hook.S.mentionIdx, 2);
  assert.equal(activeIndexOf(), 2);

  // ArrowUp moves active selection back to 1 (An)
  const evUp1 = makeEvent("keydown", { key: "ArrowUp" });
  ed.dispatchEvent(evUp1);
  assert.equal(evUp1.defaultPrevented, true);
  assert.equal(hook.S.mentionIdx, 1);
  assert.equal(activeIndexOf(), 1);

  // ArrowUp wraps from 0 to last item (index 3)
  ed.dispatchEvent(makeEvent("keydown", { key: "ArrowUp" }));
  assert.equal(activeIndexOf(), 0);
  ed.dispatchEvent(makeEvent("keydown", { key: "ArrowUp" }));
  assert.equal(activeIndexOf(), 3);
  // ArrowDown wraps back to 0 then moves to 1 (An)
  ed.dispatchEvent(makeEvent("keydown", { key: "ArrowDown" }));
  assert.equal(activeIndexOf(), 0);
  ed.dispatchEvent(makeEvent("keydown", { key: "ArrowDown" }));
  assert.equal(activeIndexOf(), 1);

  // Enter picks active mention (An) instead of calling sendText()
  const evEnter = makeEvent("keydown", { key: "Enter" });
  ed.dispatchEvent(evEnter);
  assert.equal(evEnter.defaultPrevented, true);
  assert.equal(box.hidden, true, "Enter must hide #mentions after picking");
  assert.equal(fetchCalls.length, 0, "Enter while #mentions is open must NOT call sendText()");
  let chips = ed.querySelectorAll("span.mention-tag");
  assert.equal(chips.length, 1);
  assertChip(chips[0], "u1", "@An");
  assert.equal(ed.textContent, "@An ");

  // Open #mentions again, navigate to Bình (index 2), and pick with Tab
  typeText(env, ed, "@");
  assert.equal(box.hidden, false);
  assert.equal(activeIndexOf(), 1);
  ed.dispatchEvent(makeEvent("keydown", { key: "ArrowDown" }));
  assert.equal(activeIndexOf(), 2);

  const evTab = makeEvent("keydown", { key: "Tab" });
  ed.dispatchEvent(evTab);
  assert.equal(evTab.defaultPrevented, true);
  assert.equal(box.hidden, true, "Tab must hide #mentions after picking");
  assert.equal(fetchCalls.length, 0, "Tab while #mentions is open must NOT call sendText()");
  chips = ed.querySelectorAll("span.mention-tag");
  assert.equal(chips.length, 2);
  assertChip(chips[1], "u2", "@Bình");
  assert.equal(ed.textContent, "@An @Bình ");

  // Open #mentions again, press Escape -> hides #mentions without picking or sending
  typeText(env, ed, "@");
  assert.equal(box.hidden, false);
  const evEsc = makeEvent("keydown", { key: "Escape" });
  ed.dispatchEvent(evEsc);
  assert.equal(evEsc.defaultPrevented, true);
  assert.equal(box.hidden, true, "Escape must hide #mentions");
  // keyup Escape should not reopen #mentions
  ed.dispatchEvent(makeEvent("keyup", { key: "Escape" }));
  assert.equal(box.hidden, true, "keyup Escape must keep #mentions hidden");
  assert.equal(ed.querySelectorAll("span.mention-tag").length, 2, "Escape must not insert a chip");
  assert.equal(fetchCalls.length, 0, "Escape must not call sendText()");
});

// =============================================================================
// 7. autoMentions: giữ zaloName/dName từ S.people và S.friends (loadContacts) khi S.cur chỉ có member_ids
// =============================================================================

test("7. autoMentions: khớp @zaloName và @dName từ S.people và S.friends khi S.cur chỉ có member_ids", async () => {
  const profileRow = { id: "u-dung", name: "Biệt danh", zaloName: "Dũng", dName: "Dũng Pro", avatar: "" };
  const env = createSandbox({
    onApi: async (url) => {
      if (url.startsWith("/api/contacts")) {
        return {
          friends: { rows: [profileRow] },
          groups: {
            rows: [
              { id: "g1", name: "Nhóm", avatar: "", member_ids: ["u-dung"], members: [], top_members: [], member_count: 1 },
            ],
          },
        };
      }
      return null;
    },
  });
  const { hook } = env;
  hook.S.uid = "me";
  hook.S.cur = { id: "g1", type: "group", name: "Nhóm", member_ids: ["u-dung"], members: [], top_members: [] };

  // Ca A: nạp từ S.people (/api/contacts/profiles)
  hook.S.people.set("u-dung", profileRow);
  assert.deepEqual(plainJson(hook.autoMentions("@Dũng ơi", [])), [
    { uid: "u-dung", name: "Dũng", pos: 0, len: 5 },
  ]);
  assert.deepEqual(plainJson(hook.autoMentions("@Dũng Pro ơi", [])), [
    { uid: "u-dung", name: "Dũng Pro", pos: 0, len: 9 },
  ]);

  // Ca B: xoá S.people, nạp qua loadContacts -> S.friends
  hook.S.people.clear();
  await hook.loadContacts(true);
  assert.deepEqual(plainJson(hook.autoMentions("@Dũng ơi", [])), [
    { uid: "u-dung", name: "Dũng", pos: 0, len: 5 },
  ]);
  assert.deepEqual(plainJson(hook.autoMentions("@Dũng Pro ơi", [])), [
    { uid: "u-dung", name: "Dũng Pro", pos: 0, len: 9 },
  ]);
});

// =============================================================================
// 8. loadContacts(true): cắt bỏ thành viên cũ khi server trả về member_ids đầy đủ
// =============================================================================

test("8. loadContacts(true): lọc members/top_members cũ theo member_ids đầy đủ nhưng giữ nguyên khi danh sách chưa đủ", async () => {
  // Ca A: member_ids đầy đủ (member_ids.length >= member_count) -> lọc bỏ u1, u2 đã rời nhóm, giữ u3
  {
    const env = createSandbox({
      onApi: async (url) => {
        if (url.startsWith("/api/contacts")) {
          return {
            friends: { rows: [] },
            groups: {
              rows: [
                { id: "g1", name: "Nhóm", avatar: "", member_ids: ["u3"], members: [], top_members: [], member_count: 1 },
              ],
            },
          };
        }
        return null;
      },
    });
    const { hook } = env;
    hook.S.uid = "me";
    hook.S.cur = {
      id: "g1",
      type: "group",
      name: "Nhóm",
      member_ids: ["u1", "u2", "u3"],
      members: [{ id: "u1", name: "An" }, { id: "u3", name: "Chi" }],
      top_members: [{ id: "u1", name: "An" }, { id: "u3", name: "Chi" }],
      member_count: 3,
    };

    await hook.loadContacts(true);
    assert.deepEqual(plainJson(hook.S.cur.member_ids), ["u3"]);
    assert.deepEqual(plainJson(hook.S.cur.members), [{ id: "u3", name: "Chi" }]);
    assert.deepEqual(plainJson(hook.S.cur.top_members), [{ id: "u3", name: "Chi" }]);
    assert.deepEqual(plainJson(hook.S.groups[0].member_ids), ["u3"]);
    assert.deepEqual(plainJson(hook.S.groups[0].members), [{ id: "u3", name: "Chi" }]);
    assert.deepEqual(plainJson(hook.S.groups[0].top_members), [{ id: "u3", name: "Chi" }]);
    assert.deepEqual(plainJson(hook.memberRows(hook.S.cur).map((m) => m.id)), ["u3"]);
    assert.deepEqual(plainJson(hook.autoMentions("@An ơi", [])), []);
    assert.deepEqual(plainJson(hook.autoMentions("@Chi ơi", [])), [
      { uid: "u3", name: "Chi", pos: 0, len: 4 },
    ]);
  }

  // Ca B: member_count bỏ trống nhưng server báo rõ member_ids_complete=true -> xoá u1 khỏi members
  {
    const env = createSandbox({
      onApi: async (url) => {
        if (url.startsWith("/api/contacts")) {
          return {
            friends: { rows: [] },
            groups: {
              rows: [
                { id: "g1", name: "Nhóm", avatar: "", member_ids: ["u3"], members: [], top_members: [], member_ids_complete: true },
              ],
            },
          };
        }
        return null;
      },
    });
    const { hook } = env;
    hook.S.uid = "me";
    hook.S.cur = {
      id: "g1",
      type: "group",
      name: "Nhóm",
      member_ids: ["u1"],
      members: [{ id: "u1", name: "An" }],
      top_members: [],
      member_count: 1,
    };

    await hook.loadContacts(true);
    assert.deepEqual(plainJson(hook.S.cur.members), []);
    assert.deepEqual(plainJson(hook.S.cur.member_ids), ["u3"]);
    assert.deepEqual(plainJson(hook.memberRows(hook.S.cur).map((m) => m.id)), ["u3"]);
    assert.deepEqual(plainJson(hook.autoMentions("@An ơi", [])), []);
  }

  // Ca C: danh sách chưa đủ (member_ids.length < member_count) -> giữ lại u1 trong S.cur.members
  {
    const env = createSandbox({
      onApi: async (url) => {
        if (url.startsWith("/api/contacts")) {
          return {
            friends: { rows: [] },
            groups: {
              rows: [
                { id: "g1", name: "Nhóm", avatar: "", member_ids: ["u3"], members: [], top_members: [], member_count: 50 },
              ],
            },
          };
        }
        return null;
      },
    });
    const { hook } = env;
    hook.S.uid = "me";
    hook.S.cur = {
      id: "g1",
      type: "group",
      name: "Nhóm",
      member_ids: ["u1", "u3"],
      members: [{ id: "u1", name: "An" }, { id: "u3", name: "Chi" }],
      top_members: [],
      member_count: 50,
    };

    await hook.loadContacts(true);
    assert.deepEqual(
      plainJson(hook.S.cur.members).map((m) => m.id),
      ["u1", "u3"]
    );
  }

  // Ca D: mobile chỉ nhận admins (member_count=0, member_ids_complete=false) -> giữ nguyên thành viên thường
  {
    const env = createSandbox({
      onApi: async (url) => {
        if (url.startsWith("/api/contacts")) {
          return {
            friends: { rows: [] },
            groups: {
              rows: [
                { id: "g1", name: "Nhóm", avatar: "", member_ids: ["u3"], members: [], top_members: [], member_count: 0, member_ids_complete: false },
              ],
            },
          };
        }
        return null;
      },
    });
    const { hook } = env;
    hook.S.uid = "me";
    hook.S.cur = {
      id: "g1",
      type: "group",
      name: "Nhóm",
      member_ids: ["u1", "u2", "u3"],
      members: [{ id: "u1", name: "An" }, { id: "u3", name: "Chi" }],
      top_members: [{ id: "u1", name: "An" }],
      member_count: 3,
    };

    await hook.loadContacts(true);
    assert.deepEqual(
      plainJson(hook.S.cur.members).map((m) => m.id),
      ["u1", "u3"]
    );
    assert.deepEqual(
      plainJson(hook.S.cur.top_members).map((m) => m.id),
      ["u1"]
    );
    assert.deepEqual(plainJson(hook.S.cur.member_ids), ["u1", "u2", "u3"]);
    assert.equal(hook.S.cur.member_count, 3);
    assert.deepEqual(plainJson(hook.autoMentions("@An ơi", [])), [
      { uid: "u1", name: "An", pos: 0, len: 3 },
    ]);
  }

  // Ca E: phản hồi cũ/cache thiếu cả member_count lẫn member_ids_complete -> an toàn mặc định giữ thành viên cũ
  {
    const env = createSandbox({
      onApi: async (url) => {
        if (url.startsWith("/api/contacts")) {
          return {
            friends: { rows: [] },
            groups: {
              rows: [
                { id: "g1", name: "Nhóm", avatar: "", member_ids: ["u3"], members: [], top_members: [] },
              ],
            },
          };
        }
        return null;
      },
    });
    const { hook } = env;
    hook.S.uid = "me";
    hook.S.cur = {
      id: "g1",
      type: "group",
      name: "Nhóm",
      member_ids: ["u1", "u3"],
      members: [{ id: "u1", name: "An" }, { id: "u3", name: "Chi" }],
      top_members: [],
      member_count: 2,
    };

    await hook.loadContacts(true);
    assert.deepEqual(
      plainJson(hook.S.cur.members).map((m) => m.id),
      ["u1", "u3"]
    );
    assert.deepEqual(plainJson(hook.S.cur.member_ids), ["u1", "u3"]);
    assert.deepEqual(plainJson(hook.autoMentions("@An ơi", [])), [
      { uid: "u1", name: "An", pos: 0, len: 3 },
    ]);
  }
});
