// Regression tests for composer @mention chips in static/zalo/app.js, static/zalo/app.css, and static/zalo/look.js:
// 1. Picker (updateMentions + pickMention): @Ng, member chip, caret after space, S.mentions, @Tất cả (uid="-1").
// 2. replyAutoTag: group reply prepends <span class="mention-tag" contenteditable="false" data-uid="...">@Tên</span> + " ",
//    repeated call doesn't duplicate; 1-1 and self don't tag.
// 3. Manual typing (convertTypedMentions via input): exact match, prefix ambiguity (Lan vs Lan Anh), non-matches, IME composition.
// 4. Extraction & Send (extractComposerContent, autoMentions, prepareMentionsForSend, sendText): emoji + multi-chip UTF-16 offsets,
//    normal/reply/leading-whitespace/trailing-@Tên send payloads.
// 5. Backspace & Delete: atomic chip deletion at text-node offset 0, element boundary, and before chip; S.mentions + is-empty updates.
// 6. Plain-text paste: prevents HTML injection and inserts text/plain only.
// 7. CSS contrast: .cinput .msg-in .mention-tag color-mix, background var(--accent-soft), font-weight >= 500, WCAG AA >= 4.5:1
//    across all 10 themes x 7 accents (dynamic look.js & fixed theme CSS).

"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const appJsPath = path.join(ROOT, "static", "zalo", "app.js");
const appCssPath = path.join(ROOT, "static", "zalo", "app.css");
const lookJsPath = path.join(ROOT, "static", "zalo", "look.js");

const appSrc = fs.readFileSync(appJsPath, "utf8");
const cssSrc = fs.readFileSync(appCssPath, "utf8");
const lookSrc = fs.readFileSync(lookJsPath, "utf8");

// =============================================================================
// Thorough Mock DOM (TextNode, Element, DocumentFragment, Range, Selection, Events)
// =============================================================================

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
    const isScope = rest === ":scope";
    if (isScope) return { isScope: true };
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
      let start = i;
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
        }
        else delete attrs.id;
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
        return _kids.map((k) => k.nodeType === 3 ? k.data : (k.textContent || "")).join("");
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
          cur = cur.parentNode || (cur === document ? null : null);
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

  // Tree-order helpers for Range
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
        // General cross-node deletion/extraction
        const lca = r.commonAncestorContainer;
        const pStart = pathToRoot(r.startContainer);
        const pEnd = pathToRoot(r.endContainer);
        const lcaIdx = pStart.indexOf(lca);
        const startChild = pStart[lcaIdx + 1] || null;
        const endChild = pEnd[lcaIdx + 1] || null;

        function extractStartBranch(node) {
          if (node === r.startContainer) {
            if (node.nodeType === 3) {
              const removed = node.data.slice(r.startOffset);
              node.data = node.data.slice(0, r.startOffset);
              return createTextNode(removed);
            }
            const clone = node.cloneNode(false);
            while (node._kids.length > r.startOffset) {
              const ch = node.removeChild(node._kids[r.startOffset]);
              clone.appendChild(ch);
            }
            return clone;
          }
          const idx = pStart.indexOf(node);
          const next = pStart[idx + 1];
          const pos = node._kids.indexOf(next);
          const clone = node.cloneNode(false);
          clone.appendChild(extractStartBranch(next));
          while (node._kids.length > pos + 1) {
            clone.appendChild(node.removeChild(node._kids[pos + 1]));
          }
          return clone;
        }

        function extractEndBranch(node) {
          if (node === r.endContainer) {
            if (node.nodeType === 3) {
              const removed = node.data.slice(0, r.endOffset);
              node.data = node.data.slice(r.endOffset);
              return createTextNode(removed);
            }
            const clone = node.cloneNode(false);
            for (let i = 0; i < r.endOffset; i++) clone.appendChild(node.removeChild(node._kids[0]));
            return clone;
          }
          const idx = pEnd.indexOf(node);
          const next = pEnd[idx + 1];
          const pos = node._kids.indexOf(next);
          const clone = node.cloneNode(false);
          for (let i = 0; i < pos; i++) clone.appendChild(node.removeChild(node._kids[0]));
          clone.appendChild(extractEndBranch(next));
          return clone;
        }

        const startIdxInLca = startChild ? lca._kids.indexOf(startChild) : r.startOffset;
        const endIdxInLca = endChild ? lca._kids.indexOf(endChild) : r.endOffset;
        const middle = [];
        for (let i = startChild ? startIdxInLca + 1 : startIdxInLca; i < endIdxInLca; i++) {
          middle.push(lca._kids[i]);
        }
        let caretIdx = startIdxInLca;
        if (startChild) {
          const part = extractStartBranch(startChild);
          if (frag) frag.appendChild(part);
          if (startChild.nodeType === 3 && startChild.length === 0) startChild.remove();
          else caretIdx = lca._kids.indexOf(startChild) + 1;
        }
        for (const m of middle) {
          lca.removeChild(m);
          if (frag) frag.appendChild(m);
        }
        if (endChild) {
          const part = extractEndBranch(endChild);
          if (frag) frag.appendChild(part);
          if (endChild.nodeType === 3 && endChild.length === 0) endChild.remove();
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

  // Selection with range management + modify("extend", "backward", "character")
  let selRanges = [];
  function prevTextNodeBefore(node, offset, rootLimit) {
    if (node.nodeType === 3 && offset > 0) return { node, offset };
    let cur = node;
    let curIdx = node.nodeType === 1 ? offset : null;
    while (cur) {
      let sib;
      if (curIdx !== null) {
        sib = cur._kids[curIdx - 1] || null;
        curIdx = null;
      } else {
        if (cur === rootLimit) return null;
        sib = cur.previousSibling;
      }
      while (sib) {
        if (sib.nodeType === 3) {
          if (sib.length > 0) return { node: sib, offset: sib.length };
          sib = sib.previousSibling;
          continue;
        }
        if (sib.nodeType === 1) {
          const inner = collectSubtreeTextNodes(sib);
          for (let i = inner.length - 1; i >= 0; i--) {
            if (inner[i].length > 0) return { node: inner[i], offset: inner[i].length };
          }
        }
        sib = sib.previousSibling;
      }
      if (cur === rootLimit) return null;
      cur = cur.parentNode;
    }
    return null;
  }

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
    modify(alter, direction, granularity) {
      if (alter === "extend" && direction === "backward" && granularity === "character") {
        if (!selRanges.length) return;
        const r = selRanges[0];
        const rootLimit = document.activeElement && document.activeElement.nodeType === 1 ? document.activeElement : document.body;
        const pos = prevTextNodeBefore(r.startContainer, r.startOffset, rootLimit);
        if (pos) r.setStart(pos.node, pos.offset - 1);
      }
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

  // Seed minimal real layout needed by static/zalo/app.js init & composer tests
  const appEl = createElement("div"); appEl.id = "app";
  const mainPane = createElement("div"); mainPane.id = "mainpane";
  const paneChat = createElement("div"); paneChat.id = "pane-chat";
  const chatHead = createElement("div"); chatHead.className = "head";
  const chatAv = createElement("div"); chatAv.id = "chat-av";
  const chatName = createElement("div"); chatName.id = "chat-name";
  const chatNotice = createElement("div"); chatNotice.id = "chat-notice"; chatNotice.hidden = true;
  chatHead.append(chatAv, chatName);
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
  appEl.appendChild(mainPane);
  bodyEl.appendChild(appEl);

  for (const id of [
    "me-btn", "btn-cog", "chat-back", "q", "btn-reload", "btn-font", "btn-call", "btn-video",
    "btn-info", "btn-thread-svc", "btn-attach", "btn-img", "file-in", "img-in", "btn-sticker",
    "btn-rec", "btn-emoji", "qr-again", "qr-back", "btn-more", "list", "info", "qr",
    "emoji", "stickers", "attach-tray", "toast",
  ]) {
    const el = createElement(id === "file-in" || id === "img-in" || id === "q" ? "input" : "div");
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
  const sendfileCalls = [];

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
    FormData: class {
      constructor() { this._entries = []; }
      append(k, v, n) { this._entries.push([String(k), v, n]); }
      get(k) { const f = this._entries.find(([key]) => key === String(k)); return f ? f[1] : null; }
    },
    File: class {},
    Blob: class {},
    URL: Object.assign(function FakeURL(u, b) { return new URL(u, b || "http://localhost:8095"); }, {
      createObjectURL: () => "blob:mock",
      revokeObjectURL: () => {},
    }),
    fetch: async (url, init = {}) => {
      const sUrl = String(url);
      const method = String(init.method || "GET").toUpperCase();
      const body = typeof init.body === "string" ? JSON.parse(init.body) : null;
      if (method === "POST" && /\/api\/thread\/[^/]+\/sendfile(?:\?|$)/.test(sUrl)) {
        sendfileCalls.push({ url: sUrl, method, form: init.body });
        if (typeof options.onSendFile === "function") {
          const custom = await options.onSendFile({ url: sUrl, method, form: init.body, callIndex: sendfileCalls.length - 1 });
          if (custom && typeof custom === "object") {
            const payload = custom.body !== undefined ? custom.body : custom;
            const status = custom.status || (payload && payload.error ? 502 : 200);
            return { ok: status >= 200 && status < 300, status, json: async () => payload, text: async () => JSON.stringify(payload) };
          }
        }
        return { ok: true, status: 200, json: async () => ({ ok: true }), text: async () => '{"ok":true}' };
      }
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

  return { sandbox, hook: hookData, document, selection, makeEvent, fetchCalls, sendfileCalls };
}

function setupGroup(env) {
  const { hook, document, selection } = env;
  hook.S.uid = "me";
  hook.S.me = { id: "me", name: "Tôi", avatar: "" };
  hook.S.cur = {
    id: "g1",
    type: "group",
    name: "Nhóm thử nghiệm",
    members: [
      { id: "u1", name: "Nguyễn Huy Văn" },
      { id: "u2", name: "Lan" },
      { id: "u3", name: "Lan Anh" },
      { id: "u4", name: "Long" },
      { id: "me", name: "Tôi" },
    ],
    member_ids: ["u1", "u2", "u3", "u4", "me"],
    top_members: [],
  };
  hook.S.replyTo = null;
  hook.S.mentions = [];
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
// 1. Picker (updateMentions + pickMention)
// =============================================================================

test("1. Picker: @Ng opens #mentions; picking member replaces @Ng with chip + space, caret after space, S.mentions updated; also @All (thẻ cả nhóm của Zalo là «@All»)", () => {
  const env = createSandbox();
  const { hook, document, selection } = env;
  const ed = setupGroup(env);
  const box = document.getElementById("mentions");

  typeText(env, ed, "@Ng");
  assert.equal(box.hidden, false, "#mentions must open on @Ng in group");

  const buttons = box.querySelectorAll("button");
  const vanBtn = buttons.find((b) => b.textContent.includes("Nguyễn Huy Văn"));
  assert.ok(vanBtn, "picker must list Nguyễn Huy Văn for @Ng");

  vanBtn.dispatchEvent(env.makeEvent("click"));

  assert.equal(box.hidden, true, "#mentions must hide after picking");
  assertChip(ed.firstChild, "u1", "@Nguyễn Huy Văn");
  assert.equal(ed.childNodes[1].nodeType, 3);
  assert.equal(ed.childNodes[1].data, " ");
  assert.equal(ed.textContent, "@Nguyễn Huy Văn ");
  assert.deepEqual(plainJson(hook.S.mentions), [{ uid: "u1", name: "Nguyễn Huy Văn" }]);

  assert.equal(selection.rangeCount, 1);
  const r1 = selection.getRangeAt(0);
  assert.equal(r1.collapsed, true);
  assert.equal(r1.startContainer, ed.childNodes[1]);
  assert.equal(r1.startOffset, 1, "caret must stand right after trailing space");

  // Thẻ cả nhóm (uid="-1") — chữ «@All» như Zalo PC/điện thoại.
  typeText(env, ed, "@Al");
  assert.equal(box.hidden, false, "#mentions must open on @Al");
  const allBtn = box.querySelectorAll("button").find((b) => b.textContent.includes("All · Báo cho cả nhóm"));
  assert.ok(allBtn, "picker must list All for @Al");
  assert.ok(!box.querySelectorAll("button").some((b) => b.textContent.includes("Tất cả")), "không còn nhãn «Tất cả»");
  allBtn.dispatchEvent(env.makeEvent("click"));

  const chips = ed.querySelectorAll("span.mention-tag");
  assert.equal(chips.length, 2);
  assertChip(chips[1], "-1", "@All");
  assert.equal(ed.textContent, "@Nguyễn Huy Văn @All ");
  assert.deepEqual(plainJson(hook.S.mentions), [
    { uid: "u1", name: "Nguyễn Huy Văn" },
    { uid: "-1", name: "All" },
  ]);
  const r2 = selection.getRangeAt(0);
  assert.equal(r2.collapsed, true);
  assert.equal(r2.startContainer.nodeType, 3);
  assert.equal(r2.startContainer.data, " ");
  assert.equal(r2.startOffset, 1);
});

// =============================================================================
// 2. replyAutoTag
// =============================================================================

test("2. replyAutoTag: group reply prepends chip + space without duplicating; 1-1 and self do not tag", () => {
  const env = createSandbox();
  const { hook, document } = env;
  const ed = setupGroup(env);

  hook.replyAutoTag({ sender_id: "u1", sender_name: "Nguyễn Huy Văn" });
  assertChip(ed.firstChild, "u1", "@Nguyễn Huy Văn");
  assert.equal(ed.childNodes[1].nodeType, 3);
  assert.equal(ed.childNodes[1].data, " ");
  assert.equal(ed.textContent, "@Nguyễn Huy Văn ");
  assert.deepEqual(plainJson(hook.S.mentions), [{ uid: "u1", name: "Nguyễn Huy Văn" }]);
  assert.equal(ed.classList.contains("is-empty"), false);

  // Repeated call does not duplicate
  hook.replyAutoTag({ sender_id: "u1", sender_name: "Nguyễn Huy Văn" });
  assert.equal(ed.querySelectorAll("span.mention-tag").length, 1);
  assert.equal(ed.textContent, "@Nguyễn Huy Văn ");
  assert.equal(hook.S.mentions.length, 1);

  // Self messages do not tag
  hook.clearComposer();
  hook.S.mentions = [];
  hook.replyAutoTag({ _out: true, sender_id: "me", sender_name: "Tôi" });
  hook.replyAutoTag({ sender_id: "me", sender_name: "Tôi" });
  assert.equal(ed.childNodes.length, 0);
  assert.equal(hook.S.mentions.length, 0);

  // 1-1 conversation does not tag
  hook.S.cur = { id: "u1", type: "user", name: "Nguyễn Huy Văn" };
  hook.replyAutoTag({ sender_id: "u1", sender_name: "Nguyễn Huy Văn" });
  assert.equal(ed.childNodes.length, 0);
  assert.equal(hook.S.mentions.length, 0);
});

// =============================================================================
// 3. Manual typing (convertTypedMentions via input event)
// =============================================================================

test("3.1 Manual typing: @Nguyễn Huy Văn  converts to chip + space with caret after space", () => {
  const env = createSandbox();
  const { hook, selection } = env;
  const ed = setupGroup(env);

  typeText(env, ed, "@Nguyễn Huy Văn ");
  const chips = ed.querySelectorAll("span.mention-tag");
  assert.equal(chips.length, 1);
  assertChip(chips[0], "u1", "@Nguyễn Huy Văn");
  assert.equal(ed.childNodes[1].nodeType, 3);
  assert.equal(ed.childNodes[1].data, " ");
  assert.equal(ed.textContent, "@Nguyễn Huy Văn ");
  assert.deepEqual(plainJson(hook.S.mentions), [{ uid: "u1", name: "Nguyễn Huy Văn" }]);

  const r = selection.getRangeAt(0);
  assert.equal(r.collapsed, true);
  assert.equal(r.startContainer, ed.childNodes[1]);
  assert.equal(r.startOffset, 1);
});

test("3.2 Prefix ambiguity: @Lan  waits; @Lan Anh  chips Lan Anh; @Lan ơi chips Lan immediately with caret at end", () => {
  const env = createSandbox();
  const { selection } = env;
  const ed = setupGroup(env);

  typeText(env, ed, "@Lan ");
  assert.equal(ed.querySelectorAll("span[data-uid]").length, 0, "@Lan  must wait due to Lan Anh prefix");
  assert.equal(ed.textContent, "@Lan ");

  typeText(env, ed, "Anh ");
  const chips1 = ed.querySelectorAll("span.mention-tag");
  assert.equal(chips1.length, 1);
  assertChip(chips1[0], "u3", "@Lan Anh");
  assert.equal(ed.textContent, "@Lan Anh ");
  const r1 = selection.getRangeAt(0);
  assert.equal(r1.collapsed, true);
  assert.equal(r1.startContainer.data, " ");
  assert.equal(r1.startOffset, 1);

  // Now test @Lan ơi -> chips Lan immediately and preserves " ơi" with caret at end
  const ed2 = setupGroup(env);
  typeText(env, ed2, "@Lan ");
  assert.equal(ed2.querySelectorAll("span[data-uid]").length, 0);
  typeText(env, ed2, "ơi");
  const chips2 = ed2.querySelectorAll("span.mention-tag");
  assert.equal(chips2.length, 1);
  assertChip(chips2[0], "u2", "@Lan");
  assert.equal(ed2.childNodes[1].data, " ơi");
  assert.equal(ed2.textContent, "@Lan ơi");
  const r2 = selection.getRangeAt(0);
  assert.equal(r2.collapsed, true);
  assert.equal(r2.startContainer, ed2.childNodes[1]);
  assert.equal(r2.startOffset, 3, "caret must be at end of ' ơi'");
});

test("3.3 Non-matches: @Longer  and a@Lan.vn  do NOT convert", () => {
  const env = createSandbox();
  const ed = setupGroup(env);

  typeText(env, ed, "@Longer ");
  assert.equal(ed.querySelectorAll("span[data-uid]").length, 0);
  assert.equal(ed.textContent, "@Longer ");

  const ed2 = setupGroup(env);
  typeText(env, ed2, "a@Lan.vn ");
  assert.equal(ed2.querySelectorAll("span[data-uid]").length, 0);
  assert.equal(ed2.textContent, "a@Lan.vn ");
});

test("3.4 IME composition: does not convert while composing, converts on compositionend", () => {
  const env = createSandbox();
  const { makeEvent, selection } = env;
  const ed = setupGroup(env);

  ed.dispatchEvent(makeEvent("compositionstart", { data: "" }));
  typeText(env, ed, "@Nguyễn Huy Văn ");
  assert.equal(ed.querySelectorAll("span[data-uid]").length, 0, "must not convert during IME composition");

  ed.dispatchEvent(makeEvent("compositionend", { data: "@Nguyễn Huy Văn " }));
  const chips = ed.querySelectorAll("span.mention-tag");
  assert.equal(chips.length, 1, "must convert on compositionend");
  assertChip(chips[0], "u1", "@Nguyễn Huy Văn");
  assert.equal(ed.textContent, "@Nguyễn Huy Văn ");
  const r = selection.getRangeAt(0);
  assert.equal(r.collapsed, true);
  assert.equal(r.startContainer.data, " ");
  assert.equal(r.startOffset, 1);
});

// =============================================================================
// 4. Extraction & Send
// =============================================================================

test("4.1 Extraction & prepareMentionsForSend: emoji + multiple chips produce exact text and UTF-16 { uid, pos, len }", () => {
  const env = createSandbox();
  const { hook, document } = env;
  const ed = setupGroup(env);

  ed.appendChild(document.createTextNode("😀 "));
  ed.appendChild(hook.createMentionTag("u1", "Nguyễn Huy Văn"));
  ed.appendChild(document.createTextNode(" và "));
  ed.appendChild(hook.createMentionTag("u2", "Lan"));
  ed.appendChild(document.createTextNode(" nhé"));
  hook.syncMentionsFromEditor(ed);

  const extracted = hook.extractComposerContent(ed);
  assert.equal(extracted.text, "😀 @Nguyễn Huy Văn và @Lan nhé");
  assert.equal(extracted.mentions.length, 2);

  const rawMents = hook.autoMentions(extracted.text, extracted.mentions);
  const prepared = hook.prepareMentionsForSend(extracted.text, rawMents, false);
  assert.equal(prepared.text, "😀 @Nguyễn Huy Văn và @Lan nhé");
  assert.deepEqual(plainJson(prepared.mentions), [
    { uid: "u1", name: "Nguyễn Huy Văn", pos: 3, len: 15 },
    { uid: "u2", name: "Lan", pos: 22, len: 4 },
  ]);
  for (const m of prepared.mentions) {
    assert.equal(prepared.text.slice(m.pos, m.pos + m.len), "@" + m.name);
  }
});

test("4.2 sendText() in group: normal send, reply send, leading-whitespace send, and manual @Tên without trailing space", async () => {
  const env = createSandbox();
  const { hook, document, fetchCalls } = env;

  // A. Normal send with emoji + multiple chips
  let ed = setupGroup(env);
  ed.appendChild(document.createTextNode("😀 "));
  ed.appendChild(hook.createMentionTag("u1", "Nguyễn Huy Văn"));
  ed.appendChild(document.createTextNode(" và "));
  ed.appendChild(hook.createMentionTag("u2", "Lan"));
  ed.appendChild(document.createTextNode(" nhé"));
  hook.syncMentionsFromEditor(ed);

  await hook.sendText();
  assert.equal(fetchCalls.length, 1);
  assert.match(fetchCalls[0].url, /^\/api\/thread\/g1\/send/);
  assert.equal(fetchCalls[0].body.type, "group");
  assert.equal(fetchCalls[0].body.message, "😀 @Nguyễn Huy Văn và @Lan nhé");
  assert.deepEqual(fetchCalls[0].body.mentions, [
    { uid: "u1", name: "Nguyễn Huy Văn", pos: 3, len: 15 },
    { uid: "u2", name: "Lan", pos: 22, len: 4 },
  ]);
  for (const m of fetchCalls[0].body.mentions) {
    assert.equal(fetchCalls[0].body.message.slice(m.pos, m.pos + m.len), "@" + m.name);
  }

  // B. Reply send
  ed = setupGroup(env);
  const targetMsg = {
    id: "m10",
    sender_id: "u1",
    sender_name: "Nguyễn Huy Văn",
    text: "họp nhé",
    raw: { cliMsgId: "cli-10", uidFrom: "u1", ts: 1700000000 },
  };
  hook.setReply(targetMsg);
  ed.appendChild(document.createTextNode("đồng ý"));
  await hook.sendText();

  assert.equal(fetchCalls.length, 2);
  assert.match(fetchCalls[1].url, /^\/api\/svc\/quote_message/);
  assert.equal(fetchCalls[1].body.text, "@Nguyễn Huy Văn đồng ý");
  assert.deepEqual(fetchCalls[1].body.mentions, [
    { uid: "u1", name: "Nguyễn Huy Văn", pos: 0, len: 15 },
  ]);
  assert.equal(fetchCalls[1].body.text.slice(0, 15), "@Nguyễn Huy Văn");

  // C1. Leading-whitespace normal send (no styles -> trimmed consistently)
  ed = setupGroup(env);
  ed.appendChild(document.createTextNode("  "));
  ed.appendChild(hook.createMentionTag("u2", "Lan"));
  ed.appendChild(document.createTextNode(" hi"));
  hook.syncMentionsFromEditor(ed);
  await hook.sendText();

  assert.equal(fetchCalls.length, 3);
  assert.equal(fetchCalls[2].body.message, "@Lan hi");
  assert.deepEqual(fetchCalls[2].body.mentions, [{ uid: "u2", name: "Lan", pos: 0, len: 4 }]);
  assert.equal(fetchCalls[2].body.message.slice(0, 4), "@Lan");

  // C2. Leading-whitespace normal send WITH bold style (untrimmed -> pos accounts for leading spaces)
  ed = setupGroup(env);
  ed.appendChild(document.createTextNode("  "));
  ed.appendChild(hook.createMentionTag("u2", "Lan"));
  const b = document.createElement("b");
  b.textContent = " hi";
  ed.appendChild(b);
  hook.syncMentionsFromEditor(ed);
  await hook.sendText();

  assert.equal(fetchCalls.length, 4);
  assert.equal(fetchCalls[3].body.message, "  @Lan hi");
  assert.deepEqual(fetchCalls[3].body.mentions, [{ uid: "u2", name: "Lan", pos: 2, len: 4 }]);
  assert.equal(fetchCalls[3].body.message.slice(2, 6), "@Lan");

  // C3. Leading-whitespace reply send (trimmed -> pos shifted by leadTrim)
  ed = setupGroup(env);
  hook.S.replyTo = targetMsg;
  ed.appendChild(document.createTextNode("  "));
  ed.appendChild(hook.createMentionTag("u2", "Lan"));
  ed.appendChild(document.createTextNode(" hi"));
  hook.syncMentionsFromEditor(ed);
  await hook.sendText();

  assert.equal(fetchCalls.length, 5);
  assert.match(fetchCalls[4].url, /^\/api\/svc\/quote_message/);
  assert.equal(fetchCalls[4].body.text, "@Lan hi");
  assert.deepEqual(fetchCalls[4].body.mentions, [{ uid: "u2", name: "Lan", pos: 0, len: 4 }]);
  assert.equal(fetchCalls[4].body.text.slice(0, 4), "@Lan");

  // D. Manual @Tên at end without trailing space
  ed = setupGroup(env);
  typeText(env, ed, "chào @Lan");
  assert.equal(ed.querySelectorAll("span[data-uid]").length, 0, "no trailing space yet before send");
  await hook.sendText();

  assert.equal(fetchCalls.length, 6);
  assert.match(fetchCalls[5].url, /^\/api\/thread\/g1\/send/);
  assert.equal(fetchCalls[5].body.message, "chào @Lan");
  assert.deepEqual(fetchCalls[5].body.mentions, [{ uid: "u2", name: "Lan", pos: 5, len: 4 }]);
  assert.equal(fetchCalls[5].body.message.slice(5, 9), "@Lan");
});

// =============================================================================
// 5. Backspace & Delete
// =============================================================================

test("5.1 Backspace after chip (text-node offset 0 and element boundary) deletes chip atomically and updates S.mentions & is-empty", () => {
  const env = createSandbox();
  const { hook, document, selection, makeEvent } = env;

  // Case A: caret at text-node offset 0 immediately after chip, with trailing text
  let ed = setupGroup(env);
  const chip1 = hook.createMentionTag("u1", "Nguyễn Huy Văn");
  const afterText = document.createTextNode(" chào");
  ed.append(chip1, afterText);
  ed.classList.remove("is-empty");
  hook.syncMentionsFromEditor(ed);
  selection.collapse(afterText, 0);

  const ev1 = makeEvent("keydown", { key: "Backspace" });
  ed.dispatchEvent(ev1);
  assert.equal(ev1.defaultPrevented, true, "Backspace after chip must call preventDefault()");
  assert.equal(ed.querySelectorAll("span[data-uid]").length, 0);
  assert.equal(ed.textContent, " chào");
  assert.deepEqual(plainJson(hook.S.mentions), []);
  assert.equal(ed.classList.contains("is-empty"), false);

  // Case B: caret at text-node offset 0 with empty text node -> is-empty becomes true
  ed = setupGroup(env);
  const chip2 = hook.createMentionTag("u1", "Nguyễn Huy Văn");
  const emptyAfter = document.createTextNode("");
  ed.append(chip2, emptyAfter);
  ed.classList.remove("is-empty");
  hook.syncMentionsFromEditor(ed);
  selection.collapse(emptyAfter, 0);

  const ev2 = makeEvent("keydown", { key: "Backspace" });
  ed.dispatchEvent(ev2);
  assert.equal(ev2.defaultPrevented, true);
  assert.equal(ed.querySelectorAll("span[data-uid]").length, 0);
  assert.deepEqual(plainJson(hook.S.mentions), []);
  assert.equal(ed.classList.contains("is-empty"), true);

  // Case C: caret at element boundary (ed, 1) immediately after chip
  ed = setupGroup(env);
  const chip3 = hook.createMentionTag("u1", "Nguyễn Huy Văn");
  ed.appendChild(chip3);
  ed.classList.remove("is-empty");
  hook.syncMentionsFromEditor(ed);
  selection.collapse(ed, 1);

  const ev3 = makeEvent("keydown", { key: "Backspace" });
  ed.dispatchEvent(ev3);
  assert.equal(ev3.defaultPrevented, true);
  assert.equal(ed.querySelectorAll("span[data-uid]").length, 0);
  assert.equal(ed.textContent, "");
  assert.deepEqual(plainJson(hook.S.mentions), []);
  assert.equal(ed.classList.contains("is-empty"), true);
});

test("5.2 Delete immediately before chip deletes entire chip atomically and updates S.mentions & is-empty", () => {
  const env = createSandbox();
  const { hook, document, selection, makeEvent } = env;

  // Case A: caret at element boundary (ed, 0) before [chip]
  let ed = setupGroup(env);
  const chip1 = hook.createMentionTag("u2", "Lan");
  ed.appendChild(chip1);
  ed.classList.remove("is-empty");
  hook.syncMentionsFromEditor(ed);
  selection.collapse(ed, 0);

  const ev1 = makeEvent("keydown", { key: "Delete" });
  ed.dispatchEvent(ev1);
  assert.equal(ev1.defaultPrevented, true, "Delete before chip must call preventDefault()");
  assert.equal(ed.querySelectorAll("span[data-uid]").length, 0);
  assert.deepEqual(plainJson(hook.S.mentions), []);
  assert.equal(ed.classList.contains("is-empty"), true);

  // Case B: caret at end of preceding text node before chip
  ed = setupGroup(env);
  const preText = document.createTextNode("chào ");
  const chip2 = hook.createMentionTag("u2", "Lan");
  ed.append(preText, chip2);
  ed.classList.remove("is-empty");
  hook.syncMentionsFromEditor(ed);
  selection.collapse(preText, preText.length);

  const ev2 = makeEvent("keydown", { key: "Delete" });
  ed.dispatchEvent(ev2);
  assert.equal(ev2.defaultPrevented, true);
  assert.equal(ed.querySelectorAll("span[data-uid]").length, 0);
  assert.equal(ed.textContent, "chào ");
  assert.deepEqual(plainJson(hook.S.mentions), []);
  assert.equal(ed.classList.contains("is-empty"), false);
});

// =============================================================================
// 6. Plain-text paste
// =============================================================================

test("6. Plain-text paste prevents default and inserts text/plain only (no <b>, no pasted <span>)", () => {
  const env = createSandbox();
  const { makeEvent } = env;
  const ed = setupGroup(env);

  const pasteEv = makeEvent("paste", {
    clipboardData: {
      files: [],
      items: [],
      getData(type) {
        if (type === "text/html") return "<b>@An</b> <span>hi</span>";
        if (type === "text/plain") return "@An hi";
        return "";
      },
    },
  });
  ed.dispatchEvent(pasteEv);

  assert.equal(pasteEv.defaultPrevented, true, "paste must call preventDefault()");
  assert.equal(ed.textContent, "@An hi");
  assert.equal(ed.querySelectorAll("b").length, 0, "pasted <b> must not be inserted");
  assert.equal(ed.querySelectorAll("span").length, 0, "pasted <span> must not be inserted");
});

// =============================================================================
// 7. CSS contrast check across all 10 themes x 7 accents
// =============================================================================

function parseCssDecls(body) {
  const decls = [];
  for (const part of body.split(";")) {
    const trimmed = part.trim();
    if (!trimmed) continue;
    const colon = trimmed.indexOf(":");
    if (colon < 0) continue;
    decls.push([trimmed.slice(0, colon).trim(), trimmed.slice(colon + 1).trim()]);
  }
  return decls;
}

function declMap(body) {
  const map = new Map();
  for (const [k, v] of parseCssDecls(body)) map.set(k, v);
  return map;
}

function extractCssBlock(src, selectorRegex) {
  const m = selectorRegex.exec(src);
  assert.ok(m, `missing CSS block matching ${selectorRegex}`);
  let idx = m.index + m[0].length;
  let depth = 1;
  while (idx < src.length && depth > 0) {
    if (src[idx] === "{") depth++;
    else if (src[idx] === "}") depth--;
    idx++;
  }
  assert.equal(depth, 0, `unclosed CSS block for ${selectorRegex}`);
  return src.slice(m.index + m[0].length, idx - 1);
}

function tryExtractCssBlock(src, selectorRegex) {
  const m = selectorRegex.exec(src);
  if (!m) return null;
  let idx = m.index + m[0].length;
  let depth = 1;
  while (idx < src.length && depth > 0) {
    if (src[idx] === "{") depth++;
    else if (src[idx] === "}") depth--;
    idx++;
  }
  assert.equal(depth, 0, `unclosed CSS block for ${selectorRegex}`);
  return src.slice(m.index + m[0].length, idx - 1);
}

function extractAllCssBlocks(src, selectorRegex) {
  const out = [];
  const flags = selectorRegex.flags.includes("g") ? selectorRegex.flags : selectorRegex.flags + "g";
  const re = new RegExp(selectorRegex.source, flags);
  let m;
  while ((m = re.exec(src)) !== null) {
    let idx = m.index + m[0].length;
    let depth = 1;
    while (idx < src.length && depth > 0) {
      if (src[idx] === "{") depth++;
      else if (src[idx] === "}") depth--;
      idx++;
    }
    assert.equal(depth, 0, `unclosed CSS block for ${selectorRegex}`);
    out.push(src.slice(m.index + m[0].length, idx - 1));
  }
  return out;
}

function parseHexRgb(hex) {
  const h = hex.trim().toLowerCase();
  if (/^#[0-9a-f]{6}$/.test(h)) {
    return [parseInt(h.slice(1, 3), 16), parseInt(h.slice(3, 5), 16), parseInt(h.slice(5, 7), 16)];
  }
  if (/^#[0-9a-f]{3}$/.test(h)) {
    return [parseInt(h[1] + h[1], 16), parseInt(h[2] + h[2], 16), parseInt(h[3] + h[3], 16)];
  }
  throw new Error(`Unsupported color literal: ${hex}`);
}

function splitTopLevelArgs(str) {
  const out = [];
  let depth = 0, start = 0;
  for (let i = 0; i < str.length; i++) {
    const ch = str[i];
    if (ch === "(") depth++;
    else if (ch === ")") depth--;
    else if (ch === "," && depth === 0) { out.push(str.slice(start, i).trim()); start = i + 1; }
  }
  out.push(str.slice(start).trim());
  return out;
}

function splitTopLevelSpace(str) {
  let depth = 0, splitIdx = -1;
  for (let i = 0; i < str.length; i++) {
    const ch = str[i];
    if (ch === "(") depth++;
    else if (ch === ")") depth--;
    else if (/\s/.test(ch) && depth === 0) splitIdx = i;
  }
  assert.ok(splitIdx > 0, `Expected top-level space in color-mix arg: ${str}`);
  return [str.slice(0, splitIdx).trim(), str.slice(splitIdx + 1).trim()];
}

function evalCssPercent(expr, vars) {
  const s = expr.trim();
  if (s.endsWith("%")) return parseFloat(s.slice(0, -1));
  if (s.startsWith("var(") && s.endsWith(")")) {
    const args = splitTopLevelArgs(s.slice(4, -1));
    const key = args[0];
    if (vars.has(key)) return evalCssPercent(vars.get(key), vars);
    if (args.length > 1) return evalCssPercent(args[1], vars);
  }
  throw new Error(`Unsupported CSS percentage expression: ${s}`);
}

function evalCssColor(expr, vars) {
  const s = expr.trim();
  if (s.startsWith("#")) return parseHexRgb(s);
  if (s.startsWith("var(") && s.endsWith(")")) {
    const args = splitTopLevelArgs(s.slice(4, -1));
    const key = args[0];
    if (vars.has(key)) return evalCssColor(vars.get(key), vars);
    if (args.length > 1) return evalCssColor(args[1], vars);
    throw new Error(`Unresolved CSS variable: ${key}`);
  }
  if (s.startsWith("color-mix(") && s.endsWith(")")) {
    const args = splitTopLevelArgs(s.slice("color-mix(".length, -1));
    assert.equal(args[0], "in srgb");
    assert.equal(args.length, 3);
    const [c1Expr, pctExpr] = splitTopLevelSpace(args[1]);
    const p1 = evalCssPercent(pctExpr, vars) / 100;
    const p2 = 1 - p1;
    const rgb1 = evalCssColor(c1Expr, vars);
    const rgb2 = evalCssColor(args[2], vars);
    return [rgb1[0] * p1 + rgb2[0] * p2, rgb1[1] * p1 + rgb2[1] * p2, rgb1[2] * p1 + rgb2[2] * p2];
  }
  throw new Error(`Unsupported CSS color expression: ${s}`);
}

function relLum([r8, g8, b8]) {
  const [r, g, b] = [r8, g8, b8].map((v) => {
    const c = v / 255;
    return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrastRatio(rgbA, rgbB) {
  const [l1, l2] = [relLum(rgbA), relLum(rgbB)].sort((a, b) => b - a);
  return (l1 + 0.05) / (l2 + 0.05);
}

function loadLookModule({ isDark = false } = {}) {
  let darkMode = Boolean(isDark);
  const props = new Map();
  const rootEl = {
    dataset: {},
    style: {
      setProperty(k, v) { props.set(k, String(v)); },
      removeProperty(k) { props.delete(k); },
      getPropertyValue(k) { return props.get(k) || ""; },
    },
  };
  const ctx = {
    window: null,
    document: { readyState: "loading", documentElement: rootEl, addEventListener() {} },
    localStorage: { getItem: () => null, setItem() {} },
    matchMedia: (q) => ({ matches: String(q).includes("prefers-color-scheme: dark") ? darkMode : false }),
    setTimeout,
    clearTimeout,
    Promise,
    JSON,
    Object,
    Number,
    Math,
  };
  ctx.window = ctx;
  ctx.globalThis = ctx;
  vm.createContext(ctx);
  vm.runInContext(lookSrc, ctx, { filename: lookJsPath });
  return {
    Look: ctx.Look,
    props,
    setDark(v) { darkMode = Boolean(v); },
  };
}

test("7. CSS contrast: .cinput .msg-in .mention-tag checks both Safari 15 fallback and @supports color-mix() with WCAG AA >= 4.5:1 across all 10 themes x 7 accents", () => {
  const tagBaseBody = extractCssBlock(cssSrc, /(?:^|\n)\.cinput\s+\.msg-in\s+\.mention-tag\s*\{/);
  const tagBaseDecls = parseCssDecls(tagBaseBody);
  const tagBaseMap = declMap(tagBaseBody);

  const baseColorDecls = tagBaseDecls.filter(([k]) => k === "color").map(([, v]) => v);
  assert.ok(baseColorDecls.length >= 1, ".cinput .msg-in .mention-tag base rule must declare color");
  const baseColor = baseColorDecls[baseColorDecls.length - 1];
  assert.equal(
    baseColor,
    "var(--mention-tag-fg, var(--accent-fg))",
    `unexpected Safari 15 base .cinput .msg-in .mention-tag color: ${baseColor}`
  );

  const bgExpr = tagBaseMap.get("background") || tagBaseMap.get("background-color");
  assert.equal(bgExpr, "var(--accent-soft)", ".cinput .msg-in .mention-tag background must use var(--accent-soft)");

  const fw = Number(tagBaseMap.get("font-weight"));
  assert.ok(fw >= 500, `expected font-weight >= 500, got ${tagBaseMap.get("font-weight")}`);

  const supportsBody = extractAllCssBlocks(
    cssSrc,
    /@supports\s*\(\s*color:\s*color-mix\(in srgb,\s*red 50%,\s*blue\)\s*\)\s*\{/
  ).join("\n");
  assert.ok(supportsBody.length > 0, "app.css must contain @supports (color: color-mix(in srgb, red 50%, blue))");

  const tagSupportsBody = extractCssBlock(supportsBody, /\.cinput\s+\.msg-in\s+\.mention-tag\s*\{/);
  const supportsColorDecls = parseCssDecls(tagSupportsBody).filter(([k]) => k === "color").map(([, v]) => v);
  assert.ok(supportsColorDecls.length >= 1, "@supports .cinput .msg-in .mention-tag must declare color");
  const modernColor = supportsColorDecls[supportsColorDecls.length - 1];
  assert.match(
    modernColor,
    /^color-mix\(\s*in srgb\s*,\s*var\(--accent-fg\)\s+76%\s*,\s*var\(--text\)\s*\)$/,
    `unexpected @supports .cinput .msg-in .mention-tag color: ${modernColor}`
  );

  const rootBlock = extractCssBlock(cssSrc, /(?:^|\n):root\s*\{/);
  const darkBlock = extractCssBlock(cssSrc, /(?:^|\n):root\[data-theme="dark"\]\s*\{/);
  const autoDarkOuter = extractCssBlock(cssSrc, /@media\s*\(\s*prefers-color-scheme:\s*dark\s*\)\s*\{/);
  const autoDarkBlock = extractCssBlock(autoDarkOuter, /:root\[data-theme="auto"\]\s*\{/);
  const midnightBlock = extractCssBlock(cssSrc, /(?:^|\n):root\[data-theme="midnight"\]\s*\{/);
  const contrastBlock = extractCssBlock(cssSrc, /(?:^|\n):root\[data-theme="contrast"\]\s*\{/);
  const sepiaBlock = extractCssBlock(cssSrc, /(?:^|\n):root\[data-theme="sepia"\]\s*\{/);
  const forestBlock = extractCssBlock(cssSrc, /(?:^|\n):root\[data-theme="forest"\]\s*\{/);
  const amoledBlock = extractCssBlock(cssSrc, /(?:^|\n):root\[data-theme="amoled"\]\s*\{/);
  const roseBlock = extractCssBlock(cssSrc, /(?:^|\n):root\[data-theme="rose"\]\s*\{/);
  const oceanBlock = extractCssBlock(cssSrc, /(?:^|\n):root\[data-theme="ocean"\]\s*\{/);
  const workspaceBlock = extractCssBlock(cssSrc, /(?:^|\n):root\[data-theme="workspace"\]\s*\{/);

  const rootSupportsBlock = extractCssBlock(supportsBody, /:root\s*\{/);
  const autoDarkSupportsOuter = tryExtractCssBlock(supportsBody, /@media\s*\(\s*prefers-color-scheme:\s*dark\s*\)\s*\{/);

  const rootVars = declMap(rootBlock);
  const rootSupportsVars = declMap(rootSupportsBlock);
  const accentsMatch = lookSrc.match(/var\s+ACCENTS\s*=\s*\{([^}]*)\}/);
  assert.ok(accentsMatch, "could not find ACCENTS in look.js");
  const accents = [...accentsMatch[1].matchAll(/([a-z]+)\s*:\s*"(#[0-9a-fA-F]{6})"/g)].map((m) => ({
    key: m[1],
    hex: m[2],
  }));
  assert.equal(accents.length, 7);

  const themes = [
    ["light", rootBlock, rootSupportsBlock],
    ["dark", darkBlock, tryExtractCssBlock(supportsBody, /:root\[data-theme="dark"\]\s*\{/)],
    ["auto-dark", autoDarkBlock, autoDarkSupportsOuter ? tryExtractCssBlock(autoDarkSupportsOuter, /:root\[data-theme="auto"\]\s*\{/) : null],
    ["midnight", midnightBlock, tryExtractCssBlock(supportsBody, /:root\[data-theme="midnight"\]\s*\{/)],
    ["contrast", contrastBlock, tryExtractCssBlock(supportsBody, /:root\[data-theme="contrast"\]\s*\{/)],
    ["sepia", sepiaBlock, tryExtractCssBlock(supportsBody, /:root\[data-theme="sepia"\]\s*\{/)],
    ["forest", forestBlock, tryExtractCssBlock(supportsBody, /:root\[data-theme="forest"\]\s*\{/)],
    ["amoled", amoledBlock, tryExtractCssBlock(supportsBody, /:root\[data-theme="amoled"\]\s*\{/)],
    ["rose", roseBlock, tryExtractCssBlock(supportsBody, /:root\[data-theme="rose"\]\s*\{/)],
    ["ocean", oceanBlock, tryExtractCssBlock(supportsBody, /:root\[data-theme="ocean"\]\s*\{/)],
    ["workspace", workspaceBlock, tryExtractCssBlock(supportsBody, /:root\[data-theme="workspace"\]\s*\{/)],
  ];

  const { Look, props, setDark } = loadLookModule();

  for (const [themeName, themeBlock, themeSupportsBlock] of themes) {
    const themeVars = declMap(themeBlock);
    const themeSupportsVars = themeSupportsBlock ? declMap(themeSupportsBlock) : new Map();

    for (const acc of accents) {
      setDark(themeName === "auto-dark");
      Look.set({ theme: themeName === "auto-dark" ? "auto" : themeName, accent: acc.key });

      // 1) Safari 15 fallback — Dynamic look.js
      const safariDynVars = new Map([...rootVars, ...themeVars, ...props]);
      const safariDynRatio = contrastRatio(
        evalCssColor(baseColor, safariDynVars),
        evalCssColor(bgExpr, safariDynVars)
      );
      assert.ok(
        safariDynRatio >= 4.5,
        `Safari 15 Dynamic look.js contrast < 4.5 for theme=${themeName}, accent=${acc.key} (${acc.hex}): ${safariDynRatio.toFixed(2)}:1`
      );

      // 2) Safari 15 fallback — Fixed theme CSS
      const safariFixedVars = new Map([...rootVars, ...themeVars]);
      safariFixedVars.set("--accent", acc.hex);
      const safariFixedRatio = contrastRatio(
        evalCssColor(baseColor, safariFixedVars),
        evalCssColor(bgExpr, safariFixedVars)
      );
      assert.ok(
        safariFixedRatio >= 4.5,
        `Safari 15 Fixed theme contrast < 4.5 for theme=${themeName}, accent=${acc.key} (${acc.hex}): ${safariFixedRatio.toFixed(2)}:1`
      );

      // 3) Modern @supports (color: color-mix(...)) — Dynamic look.js
      const modernDynVars = new Map([...rootVars, ...rootSupportsVars, ...themeVars, ...themeSupportsVars, ...props]);
      const modernDynRatio = contrastRatio(
        evalCssColor(modernColor, modernDynVars),
        evalCssColor(bgExpr, modernDynVars)
      );
      assert.ok(
        modernDynRatio >= 4.5,
        `Modern @supports Dynamic look.js contrast < 4.5 for theme=${themeName}, accent=${acc.key} (${acc.hex}): ${modernDynRatio.toFixed(2)}:1`
      );

      // 4) Modern @supports (color: color-mix(...)) — Fixed theme CSS
      const modernFixedVars = new Map([...rootVars, ...rootSupportsVars, ...themeVars, ...themeSupportsVars]);
      modernFixedVars.set("--accent", acc.hex);
      const modernFixedRatio = contrastRatio(
        evalCssColor(modernColor, modernFixedVars),
        evalCssColor(bgExpr, modernFixedVars)
      );
      assert.ok(
        modernFixedRatio >= 4.5,
        `Modern @supports Fixed theme contrast < 4.5 for theme=${themeName}, accent=${acc.key} (${acc.hex}): ${modernFixedRatio.toFixed(2)}:1`
      );
    }
  }
});

// =============================================================================
// 8. Partial multi-part send recovery (M2)
// =============================================================================

const flush = () => new Promise((resolve) => setImmediate(resolve));
const flushN = async (n) => { for (let i = 0; i < n; i++) await flush(); };

test("8.1 M2: partial failure on 4000-char message merges sent part, keeps only remaining in #msg-in, and retry #btn-send sends only remaining", async () => {
  const part1Text = "a".repeat(3000);
  const part2Text = "b".repeat(1000);
  const fullText = part1Text + part2Text;
  const part1Msg = { id: "m-p1", msgId: "m-p1", sender_id: "me", sender_name: "Tôi", text: part1Text, ts: 1700000100, is_self: true };
  const part2Msg = { id: "m-p2", msgId: "m-p2", sender_id: "me", sender_name: "Tôi", text: part2Text, ts: 1700000101, is_self: true };

  let attempt = 0;
  const env = createSandbox({
    onSend: async () => {
      attempt++;
      if (attempt === 1) {
        return {
          status: 502,
          body: {
            error: "upstream timeout",
            partial: true,
            sent: [part1Msg],
            sent_parts: 1,
            parts: 2,
            remaining: part2Text,
          },
        };
      }
      return { status: 200, body: { ok: true, message: part2Msg } };
    },
  });
  const { hook, document, fetchCalls, makeEvent } = env;
  hook.S.uid = "me";
  hook.S.me = { id: "me", name: "Tôi", avatar: "" };
  hook.S.cur = { id: "u10", type: "user", name: "An" };
  hook.S.msgs = [];
  hook.S.conv = {};
  hook.S.replyTo = null;
  hook.S.mentions = [];
  hook.clearComposer();

  const ed = document.getElementById("msg-in");
  const btnSend = document.getElementById("btn-send");
  const notice = document.getElementById("chat-notice");
  ed.appendChild(document.createTextNode(fullText));
  ed.classList.remove("is-empty");

  btnSend.dispatchEvent(makeEvent("click"));
  await flushN(8);

  assert.equal(fetchCalls.length, 1);
  assert.equal(fetchCalls[0].body.message, fullText);
  assert.ok(hook.S.msgs.some((m) => m.id === "m-p1"), "part1Msg must be merged into S.msgs");
  assert.equal(notice.hidden, false, "#chat-notice must show partial error");
  assert.ok(notice.classList.contains("bad"), "#chat-notice must have .bad class");
  assert.ok(notice.textContent.includes("1/2"), "#chat-notice must state 1/2 sent parts");

  const extractedAfterPartial = hook.extractComposerContent(ed);
  assert.equal(extractedAfterPartial.text, part2Text, "composer must retain ONLY remaining 1000-char tail");
  assert.equal(ed.classList.contains("is-empty"), false);

  // Retry via #btn-send
  btnSend.dispatchEvent(makeEvent("click"));
  await flushN(8);

  assert.equal(fetchCalls.length, 2);
  assert.equal(fetchCalls[1].body.message, part2Text, "retry must send ONLY remaining 1000 chars without 3000-char prefix");
  assert.equal(hook.extractComposerContent(ed).text, "", "composer must clear after 200");
  assert.equal(ed.classList.contains("is-empty"), true);
  assert.equal(notice.hidden, true, "#chat-notice must clear after 200");
  assert.ok(hook.S.msgs.some((m) => m.id === "m-p1"));
  assert.ok(hook.S.msgs.some((m) => m.id === "m-p2"));
});

test("8.2 M2: group partial send with UTF-16 emoji, mentions, and bold/color styles rebases chips & styles cleanly on retry", async () => {
  assert.equal(typeof hookTypeCheck(), "function");
  function hookTypeCheck() {
    const probe = createSandbox();
    return probe.hook.rebasePartialComposerState;
  }

  let attempt = 0;
  const env = createSandbox({
    onSend: async () => {
      attempt++;
      if (attempt === 1) {
        return {
          status: 502,
          body: {
            error: "gateway reset",
            partial: true,
            sent: [{ id: "m-g1", msgId: "m-g1", sender_id: "me", sender_name: "Tôi", text: "😀 @Nguyễn Huy Văn ", ts: 1700000200, is_self: true }],
            sent_parts: 1,
            parts: 2,
            remaining: "😀 @Lan nhé",
          },
        };
      }
      return { status: 200, body: { ok: true, message: { id: "m-g2", msgId: "m-g2", sender_id: "me", sender_name: "Tôi", text: "😀 @Lan nhé", ts: 1700000201, is_self: true } } };
    },
  });
  const { hook, document, fetchCalls, makeEvent } = env;
  const ed = setupGroup(env);
  hook.S.msgs = [];
  hook.S.conv = {};

  // Build: <b>😀 <span data-uid="u1">@Nguyễn Huy Văn</span> <font color="#db342e">tiếp 😀 <span data-uid="u2">@Lan</span> nhé</font></b>
  // Wait: put bold + color spanning across boundary ("😀 @Nguyễn Huy Văn " + "😀 @Lan nhé")
  const b = document.createElement("b");
  b.appendChild(document.createTextNode("😀 "));
  b.appendChild(hook.createMentionTag("u1", "Nguyễn Huy Văn"));
  b.appendChild(document.createTextNode(" "));
  const font = document.createElement("font");
  font.color = "#db342e";
  font.appendChild(document.createTextNode("😀 "));
  font.appendChild(hook.createMentionTag("u2", "Lan"));
  font.appendChild(document.createTextNode(" nhé"));
  b.appendChild(font);
  ed.appendChild(b);
  ed.classList.remove("is-empty");
  hook.syncMentionsFromEditor(ed);

  const btnSend = document.getElementById("btn-send");
  btnSend.dispatchEvent(makeEvent("click"));
  await flushN(8);

  assert.equal(fetchCalls.length, 1);
  assert.equal(fetchCalls[0].body.message, "😀 @Nguyễn Huy Văn 😀 @Lan nhé");
  assert.equal(fetchCalls[0].body.mentions.length, 2);

  // Verify rebased composer DOM
  const chips = ed.querySelectorAll("span.mention-tag");
  assert.equal(chips.length, 1, "only @Lan chip should remain in composer");
  assertChip(chips[0], "u2", "@Lan");
  assert.deepEqual(plainJson(hook.S.mentions), [{ uid: "u2", name: "Lan" }]);

  const rebasedContent = hook.extractComposerContent(ed);
  assert.equal(rebasedContent.text, "😀 @Lan nhé");
  assert.deepEqual(plainJson(rebasedContent.mentions), [{ uid: "u2", name: "Lan", pos: 3, len: 4 }]);
  assert.ok(rebasedContent.entities.some((e) => e.type === "bold" && e.offset === 0 && e.length === 11));
  assert.ok(rebasedContent.entities.some((e) => e.type === "color" && e.value === "#db342e" && e.offset === 0 && e.length === 11));

  // Retry click
  btnSend.dispatchEvent(makeEvent("click"));
  await flushN(8);

  assert.equal(fetchCalls.length, 2);
  assert.equal(fetchCalls[1].body.message, "😀 @Lan nhé");
  assert.deepEqual(plainJson(fetchCalls[1].body.mentions), [{ uid: "u2", name: "Lan", pos: 3, len: 4 }]);
  assert.deepEqual(plainJson(fetchCalls[1].body.styles), [{ start: 0, len: 11, st: "b,c_db342e" }]);
});

test("8.3 M2: non-partial failure restores full composer; thread switch during partial failure does not overwrite new thread composer", async () => {
  // Part A: Non-partial failure restores full composer
  const envA = createSandbox({
    onSend: async () => ({ status: 500, body: { error: "network down" } }),
  });
  const edA = setupGroup(envA);
  edA.appendChild(envA.document.createTextNode("xin chào "));
  edA.appendChild(envA.hook.createMentionTag("u2", "Lan"));
  edA.classList.remove("is-empty");
  envA.hook.syncMentionsFromEditor(edA);
  envA.document.getElementById("btn-send").dispatchEvent(envA.makeEvent("click"));
  await flushN(8);

  assert.equal(envA.hook.extractComposerContent(edA).text, "xin chào @Lan");
  assert.equal(edA.querySelectorAll("span.mention-tag").length, 1);
  assert.deepEqual(plainJson(envA.hook.S.mentions), [{ uid: "u2", name: "Lan" }]);

  // Part B: Thread switch while partial send is in flight
  let resolveSend;
  const envB = createSandbox({
    onSend: () => new Promise((r) => { resolveSend = r; }),
  });
  const edB = setupGroup(envB);
  envB.hook.S.msgs = [];
  envB.hook.S.conv = {};
  edB.appendChild(envB.document.createTextNode("đoạn 1 đoạn 2"));
  edB.classList.remove("is-empty");

  const sendPromise = envB.hook.sendText();
  await flushN(2);

  // User switches to another thread and types "tin mới"
  envB.hook.S.cur = { id: "u99", type: "user", name: "Khách" };
  envB.hook.S.msgs = [{ id: "existing-99", text: "cũ" }];
  envB.hook.clearComposer();
  edB.appendChild(envB.document.createTextNode("tin mới"));
  edB.classList.remove("is-empty");

  resolveSend({
    status: 502,
    body: {
      error: "timeout",
      partial: true,
      sent: [{ id: "m-old", msgId: "m-old", sender_id: "me", text: "đoạn 1 ", ts: 1700000300, is_self: true }],
      sent_parts: 1,
      parts: 2,
      remaining: "đoạn 2",
    },
  });
  await sendPromise;
  await flushN(5);

  assert.equal(envB.hook.extractComposerContent(edB).text, "tin mới", "switching thread must NOT overwrite the new thread composer");
  assert.equal(envB.hook.S.msgs.some((m) => m.id === "m-old"), false, "sent part from old thread must NOT merge into new thread's S.msgs");
});

test("8.4 M2: file (PDF) + 4000-char caption partial failure merges sent part, keeps only 1000-char remaining in #msg-in without re-queuing file, and retry #btn-send sends only remaining", async () => {
  const part1Text = "a".repeat(3000);
  const part2Text = "b".repeat(1000);
  const fullText = part1Text + part2Text;
  const pdfMsg = { id: "m-pdf", msgId: "m-pdf", sender_id: "me", sender_name: "Tôi", kind: "file", file_name: "bao-cao.pdf", ts: 1700000400, is_self: true };
  const part1Msg = { id: "m-cap1", msgId: "m-cap1", sender_id: "me", sender_name: "Tôi", text: part1Text, ts: 1700000401, is_self: true };
  const part2Msg = { id: "m-cap2", msgId: "m-cap2", sender_id: "me", sender_name: "Tôi", text: part2Text, ts: 1700000402, is_self: true };

  let sendAttempt = 0;
  const env = createSandbox({
    onSendFile: async () => ({ status: 200, body: { ok: true, message: pdfMsg } }),
    onSend: async () => {
      sendAttempt++;
      if (sendAttempt === 1) {
        return {
          status: 502,
          body: {
            error: "upstream timeout",
            partial: true,
            sent: [part1Msg],
            sent_parts: 1,
            parts: 2,
            remaining: part2Text,
          },
        };
      }
      return { status: 200, body: { ok: true, message: part2Msg } };
    },
  });
  const { hook, document, fetchCalls, sendfileCalls, makeEvent } = env;
  hook.S.uid = "me";
  hook.S.me = { id: "me", name: "Tôi", avatar: "" };
  hook.S.cur = { id: "u10", type: "user", name: "An" };
  hook.S.msgs = [];
  hook.S.conv = {};
  hook.S.replyTo = null;
  hook.S.mentions = [];
  hook.S.pending = [{ name: "bao-cao.pdf", type: "application/pdf", size: 1234 }];
  hook.renderTray();
  hook.clearComposer();

  const ed = document.getElementById("msg-in");
  const btnSend = document.getElementById("btn-send");
  const notice = document.getElementById("chat-notice");
  const tray = document.getElementById("attach-tray");
  ed.appendChild(document.createTextNode(fullText));
  ed.classList.remove("is-empty");

  btnSend.dispatchEvent(makeEvent("click"));
  await flushN(10);

  assert.equal(sendfileCalls.length, 1, "PDF must be uploaded once");
  assert.equal(sendfileCalls[0].form.get("kind"), "file");
  assert.equal(fetchCalls.length, 1, "caption must be sent once on first attempt");
  assert.equal(fetchCalls[0].body.message, fullText);
  assert.ok(hook.S.msgs.some((m) => m.id === "m-pdf"), "uploaded PDF must be merged into S.msgs");
  assert.ok(hook.S.msgs.some((m) => m.id === "m-cap1"), "first sent caption part must be merged into S.msgs");
  assert.equal(hook.S.pending.length, 0, "sent file must NOT be re-queued into S.pending");
  assert.equal(tray.hidden, true, "#attach-tray must stay hidden");
  assert.equal(notice.hidden, false, "#chat-notice must show partial error");
  assert.ok(notice.classList.contains("bad"), "#chat-notice must have .bad class");
  assert.ok(notice.textContent.includes("1/2"), "#chat-notice must state 1/2 sent parts");

  const afterPartial = hook.extractComposerContent(ed);
  assert.equal(afterPartial.text, part2Text, "composer must retain ONLY remaining 1000-char caption tail");
  assert.equal(afterPartial.text.length, 1000);
  assert.equal(ed.classList.contains("is-empty"), false);
  assert.equal(btnSend.hidden, false);

  // Retry via #btn-send
  btnSend.dispatchEvent(makeEvent("click"));
  await flushN(10);

  assert.equal(sendfileCalls.length, 1, "retry must NOT re-upload the PDF");
  assert.equal(fetchCalls.length, 2);
  assert.equal(fetchCalls[1].body.message, part2Text, "retry must send ONLY remaining 1000-char tail");
  assert.equal(hook.extractComposerContent(ed).text, "", "composer must clear after 200");
  assert.equal(ed.classList.contains("is-empty"), true);
  assert.equal(notice.hidden, true, "#chat-notice must clear after 200");
  assert.ok(hook.S.msgs.some((m) => m.id === "m-pdf"));
  assert.ok(hook.S.msgs.some((m) => m.id === "m-cap1"));
  assert.ok(hook.S.msgs.some((m) => m.id === "m-cap2"));
});

test("8.5 M2: group file (PDF) + long caption with UTF-16 emoji and @mentions partial failure rebases only tail mentions and retries without re-uploading file", async () => {
  const prefixFiller = "a".repeat(2900);
  const part1Text = "😀 @Nguyễn Huy Văn " + prefixFiller + " ";
  const part2Text = "😀 @Lan nhé";
  const pdfMsg = { id: "m-gpdf", msgId: "m-gpdf", sender_id: "me", sender_name: "Tôi", kind: "file", file_name: "tai-lieu.pdf", ts: 1700000500, is_self: true };
  const part1Msg = { id: "m-gcap1", msgId: "m-gcap1", sender_id: "me", sender_name: "Tôi", text: part1Text, ts: 1700000501, is_self: true };
  const part2Msg = { id: "m-gcap2", msgId: "m-gcap2", sender_id: "me", sender_name: "Tôi", text: part2Text, ts: 1700000502, is_self: true };

  let sendAttempt = 0;
  const env = createSandbox({
    onSendFile: async () => ({ status: 200, body: { ok: true, message: pdfMsg } }),
    onSend: async () => {
      sendAttempt++;
      if (sendAttempt === 1) {
        return {
          status: 502,
          body: {
            error: "gateway reset",
            partial: true,
            sent: [part1Msg],
            sent_parts: 1,
            parts: 2,
            remaining: part2Text,
          },
        };
      }
      return { status: 200, body: { ok: true, message: part2Msg } };
    },
  });
  const { hook, document, fetchCalls, sendfileCalls, makeEvent } = env;
  const ed = setupGroup(env);
  hook.S.msgs = [];
  hook.S.conv = {};
  hook.S.pending = [{ name: "tai-lieu.pdf", type: "application/pdf", size: 2048 }];
  hook.renderTray();

  ed.appendChild(document.createTextNode("😀 "));
  ed.appendChild(hook.createMentionTag("u1", "Nguyễn Huy Văn"));
  ed.appendChild(document.createTextNode(" " + prefixFiller + " 😀 "));
  ed.appendChild(hook.createMentionTag("u2", "Lan"));
  ed.appendChild(document.createTextNode(" nhé"));
  ed.classList.remove("is-empty");
  hook.syncMentionsFromEditor(ed);

  const btnSend = document.getElementById("btn-send");
  btnSend.dispatchEvent(makeEvent("click"));
  await flushN(10);

  assert.equal(sendfileCalls.length, 1);
  assert.equal(fetchCalls.length, 1);
  assert.equal(fetchCalls[0].body.message, part1Text + part2Text);
  assert.equal(fetchCalls[0].body.mentions.length, 2);
  assert.equal(hook.S.pending.length, 0, "sent file must NOT be re-queued");

  const chips = ed.querySelectorAll("span.mention-tag");
  assert.equal(chips.length, 1, "only @Lan chip should remain in composer");
  assertChip(chips[0], "u2", "@Lan");
  assert.deepEqual(plainJson(hook.S.mentions), [{ uid: "u2", name: "Lan" }]);

  const rebased = hook.extractComposerContent(ed);
  assert.equal(rebased.text, part2Text);
  assert.deepEqual(plainJson(rebased.mentions), [{ uid: "u2", name: "Lan", pos: 3, len: 4 }]);

  btnSend.dispatchEvent(makeEvent("click"));
  await flushN(10);

  assert.equal(sendfileCalls.length, 1, "retry must NOT re-upload file");
  assert.equal(fetchCalls.length, 2);
  assert.equal(fetchCalls[1].body.message, part2Text);
  assert.deepEqual(plainJson(fetchCalls[1].body.mentions), [{ uid: "u2", name: "Lan", pos: 3, len: 4 }]);
});

test("8.6 M2: file + caption non-partial failure restores full caption without re-queuing file; thread switch during partial caption failure does not overwrite new thread composer", async () => {
  // Part A: non-partial failure (HTTP 500) on /send after /sendfile 200
  let attemptA = 0;
  const envA = createSandbox({
    onSendFile: async () => ({ status: 200, body: { ok: true, message: { id: "m-pdf-a", kind: "file", file_name: "a.pdf", ts: 1700000600, is_self: true } } }),
    onSend: async () => {
      attemptA++;
      if (attemptA === 1) return { status: 500, body: { error: "network down" } };
      return { status: 200, body: { ok: true, message: { id: "m-cap-a", text: "xin chào @Lan", ts: 1700000601, is_self: true } } };
    },
  });
  const edA = setupGroup(envA);
  envA.hook.S.msgs = [];
  envA.hook.S.conv = {};
  envA.hook.S.pending = [{ name: "a.pdf", type: "application/pdf", size: 512 }];
  envA.hook.renderTray();
  edA.appendChild(envA.document.createTextNode("xin chào "));
  edA.appendChild(envA.hook.createMentionTag("u2", "Lan"));
  edA.classList.remove("is-empty");
  envA.hook.syncMentionsFromEditor(edA);

  const btnSendA = envA.document.getElementById("btn-send");
  btnSendA.dispatchEvent(envA.makeEvent("click"));
  await flushN(10);

  assert.equal(envA.sendfileCalls.length, 1);
  assert.equal(envA.hook.S.pending.length, 0, "uploaded file must NOT be re-queued on caption failure");
  assert.equal(envA.hook.extractComposerContent(edA).text, "xin chào @Lan");
  assert.equal(edA.querySelectorAll("span.mention-tag").length, 1);
  assert.deepEqual(plainJson(envA.hook.S.mentions), [{ uid: "u2", name: "Lan" }]);

  btnSendA.dispatchEvent(envA.makeEvent("click"));
  await flushN(10);
  assert.equal(envA.sendfileCalls.length, 1, "retry must send only caption, not re-upload file");
  assert.equal(envA.fetchCalls.length, 2);
  assert.equal(envA.fetchCalls[1].body.message, "xin chào @Lan");
  assert.deepEqual(plainJson(envA.fetchCalls[1].body.mentions), [{ uid: "u2", name: "Lan", pos: 9, len: 4 }]);

  // Part B: thread switch while caption /send is in flight after /sendfile
  let resolveSend;
  const envB = createSandbox({
    onSendFile: async () => ({ status: 200, body: { ok: true, message: { id: "m-pdf-b", kind: "file", file_name: "b.pdf", ts: 1700000700, is_self: true } } }),
    onSend: () => new Promise((r) => { resolveSend = r; }),
  });
  const edB = setupGroup(envB);
  envB.hook.S.msgs = [];
  envB.hook.S.conv = {};
  envB.hook.S.pending = [{ name: "b.pdf", type: "application/pdf", size: 512 }];
  envB.hook.renderTray();
  edB.appendChild(envB.document.createTextNode("đoạn 1 đoạn 2"));
  edB.classList.remove("is-empty");

  const sendPromise = envB.hook.sendText();
  await flushN(5);

  envB.hook.S.cur = { id: "u99", type: "user", name: "Khách" };
  envB.hook.S.msgs = [{ id: "existing-99", text: "cũ" }];
  envB.hook.clearComposer();
  edB.appendChild(envB.document.createTextNode("tin mới"));
  edB.classList.remove("is-empty");

  resolveSend({
    status: 502,
    body: {
      error: "timeout",
      partial: true,
      sent: [{ id: "m-old-cap", msgId: "m-old-cap", sender_id: "me", text: "đoạn 1 ", ts: 1700000701, is_self: true }],
      sent_parts: 1,
      parts: 2,
      remaining: "đoạn 2",
    },
  });
  await sendPromise;
  await flushN(5);

  assert.equal(envB.hook.extractComposerContent(edB).text, "tin mới", "switching thread must NOT overwrite the new thread composer");
  assert.equal(envB.hook.S.msgs.some((m) => m.id === "m-old-cap"), false, "sent caption part from old thread must NOT merge into new thread's S.msgs");
});
