/*
 * The capture's code inside the Storybook preview page. capture.mjs injects
 * it with page.addInitScript (so it runs before Storybook's own scripts and
 * sees the addons channel being created) and the tests evaluate it in plain
 * pages. Everything it offers hangs off window.__eldur.
 *
 * A classic script, not a module: init scripts and page.evaluate take source
 * text, and nothing here may depend on the page's own globals at load time.
 */
(() => {
  if (window.__eldur) return;
  const E = (window.__eldur = {});
  // Keys handed out by componentKey() are only meaningful within one page
  // load; the epoch lets capture.mjs tell keys of different loads apart.
  E.epoch = Math.random().toString(36).slice(2, 8);
  E.events = [];

  // ---------------------------------------------------------------- motion
  const MOTION_CSS =
    "*,*::before,*::after{animation:none!important;transition:none!important;caret-color:transparent!important}";
  function injectMotionStyle() {
    const host = document.head || document.documentElement;
    if (!host || document.querySelector("style[data-eldur-capture]")) return;
    const style = document.createElement("style");
    style.setAttribute("data-eldur-capture", "motion");
    style.textContent = MOTION_CSS;
    host.appendChild(style);
  }
  E.injectMotionStyle = injectMotionStyle;
  if (document.documentElement) injectMotionStyle();
  document.addEventListener("DOMContentLoaded", injectMotionStyle, { once: true });

  // ---------------------------------------------------------- CSS sources
  // Chromium cannot serialize a shorthand holding var() once a later
  // longhand overrides part of it: `background: var(--a); background-
  // attachment: fixed` reads back as `background-image: ; ...`. The text
  // the page gave the CSSOM is the only place left to find it, so rules
  // added with insertRule and sheets filled with replace() keep theirs.
  const insertedText = new WeakMap(); // CSSRule -> text given to insertRule
  const replacedText = new WeakMap(); // CSSStyleSheet -> text given to replace()
  function hookInsert(proto) {
    const original = proto && proto.insertRule;
    if (typeof original !== "function" || original.__eldur) return;
    const wrapped = function insertRule(text, index) {
      const i = original.apply(this, arguments);
      try {
        insertedText.set(this.cssRules[i], String(text));
      } catch {
        // The rule is in; only its text is not kept.
      }
      return i;
    };
    wrapped.__eldur = true;
    proto.insertRule = wrapped;
  }
  if (typeof CSSStyleSheet !== "undefined") {
    hookInsert(CSSStyleSheet.prototype);
    if (typeof CSSGroupingRule !== "undefined") hookInsert(CSSGroupingRule.prototype);
    for (const name of ["replaceSync", "replace"]) {
      const original = CSSStyleSheet.prototype[name];
      if (typeof original !== "function" || original.__eldur) continue;
      const wrapped = function (text) {
        replacedText.set(this, String(text));
        return original.apply(this, arguments);
      };
      wrapped.__eldur = true;
      CSSStyleSheet.prototype[name] = wrapped;
    }
  }

  // --------------------------------------------------------------- channel
  // Storybook's lifecycle events, logged as they arrive so that a wait can
  // start before the event that ends it is emitted.
  const EVENTS = [
    "storyRendered",
    "storyErrored",
    "storyThrewException",
    "playFunctionThrewException",
    "storyMissing",
    "storyUnchanged",
  ];
  function summarize(payload) {
    if (typeof payload === "string") return { storyId: payload };
    if (!payload || typeof payload !== "object") return {};
    const out = {};
    if (typeof payload.storyId === "string") out.storyId = payload.storyId;
    const msg = payload.message || payload.title;
    if (msg) out.message = String(msg);
    if (payload.description) out.description = String(payload.description).slice(0, 2000);
    return out;
  }
  function hook(channel) {
    if (!channel || channel.__eldurHooked || typeof channel.on !== "function") return;
    channel.__eldurHooked = true;
    for (const type of EVENTS) {
      channel.on(type, (payload) => E.events.push({ type, ...summarize(payload) }));
    }
    // The actions addon reports a call of an action arg by name. A story
    // that renders its own action() handler (Carbon's Button passes
    // onClick past its args) is only seen this way.
    channel.on("storybook/actions/action-event", (payload) => {
      const name = payload && payload.data && payload.data.name;
      if (typeof name === "string" && E.onAction) E.onAction(name);
    });
  }
  let channelValue = window.__STORYBOOK_ADDONS_CHANNEL__;
  if (channelValue) {
    hook(channelValue);
  } else {
    try {
      Object.defineProperty(window, "__STORYBOOK_ADDONS_CHANNEL__", {
        configurable: true,
        enumerable: true,
        get: () => channelValue,
        set: (v) => {
          channelValue = v;
          hook(v);
        },
      });
    } catch {
      // A page that defined it non-configurably: hooked lazily in channel().
    }
  }
  E.channel = () => {
    const c = window.__STORYBOOK_ADDONS_CHANNEL__;
    hook(c);
    return c;
  };
  E.preview = () => window.__STORYBOOK_PREVIEW__;
  E.ready = () => {
    const p = E.preview();
    return !!(p && E.channel() && p.storyStoreValue);
  };

  const delay = (ms) => new Promise((r) => setTimeout(r, ms));
  const frame = () => new Promise((r) => requestAnimationFrame(() => r()));

  /**
   * Whether the current render is still going. storyRendered comes during
   * the afterEach phase (the a11y addon's checks), and switching stories
   * before the render is finished makes Storybook reload the page.
   */
  const pending = () => {
    const r = E.preview() && E.preview().currentRender;
    if (!r) return false;
    if (typeof r.isPending === "function") {
      try {
        return r.isPending();
      } catch {
        return false;
      }
    }
    return false;
  };
  E.idle = async (timeoutMs) => {
    const start = performance.now();
    while (pending() && performance.now() - start < timeoutMs) await delay(10);
    return !pending();
  };

  /** Resolves with the outcome of the first lifecycle event after `since`. */
  E.waitStory = async (since, storyId, timeoutMs) => {
    const start = performance.now();
    const r = await E.waitEvent(since, storyId, timeoutMs);
    if (r.event === "timeout") return r;
    if (!(await E.idle(Math.max(0, timeoutMs - (performance.now() - start))))) {
      return { ok: false, event: "timeout", message: `the render of ${storyId} did not finish within ${timeoutMs} ms` };
    }
    return r;
  };

  E.waitEvent = (since, storyId, timeoutMs) =>
    new Promise((resolve) => {
      const start = performance.now();
      const check = () => {
        for (let i = since; i < E.events.length; i += 1) {
          const e = E.events[i];
          const sameStory = e.storyId === undefined || e.storyId === storyId;
          if ((e.type === "storyRendered" || e.type === "storyUnchanged") && sameStory) {
            return resolve({ ok: true, event: e.type });
          }
          if (e.type === "storyMissing") {
            return resolve({ ok: false, event: e.type, message: `story ${e.storyId || storyId} is missing` });
          }
          if (e.type === "storyErrored" || e.type === "storyThrewException") {
            return resolve({ ok: false, event: e.type, message: [e.message, e.description].filter(Boolean).join(": ") });
          }
          // The story rendered; its play function failed. The DOM shows
          // whatever state play left, which is still worth a snapshot.
          if (e.type === "playFunctionThrewException") {
            return resolve({ ok: true, event: e.type, message: e.message || "play function threw" });
          }
        }
        if (performance.now() - start > timeoutMs) {
          return resolve({ ok: false, event: "timeout", message: `no storyRendered within ${timeoutMs} ms` });
        }
        setTimeout(check, 10);
      };
      check();
    });

  /** Waits for the story the page was loaded with (iframe.html?id=…). */
  E.waitInitial = async (storyId, timeoutMs) => {
    const start = performance.now();
    while (!E.ready()) {
      if (performance.now() - start > timeoutMs) {
        return { ok: false, event: "timeout", message: "the Storybook preview did not start" };
      }
      await delay(20);
    }
    return E.waitStory(0, storyId, Math.max(0, timeoutMs - (performance.now() - start)));
  };

  const currentId = () => {
    const r = E.preview() && E.preview().currentRender;
    return r && r.story ? r.story.id : r && r.id;
  };
  E.select = async (storyId, timeoutMs) => {
    await E.idle(timeoutMs);
    const since = E.events.length;
    E.channel().emit("setCurrentStory", { storyId, viewMode: "story" });
    return E.waitStory(since, storyId, timeoutMs);
  };
  E.update = async (updatedArgs, timeoutMs) => {
    await E.idle(timeoutMs);
    const storyId = currentId();
    const since = E.events.length;
    E.channel().emit("updateStoryArgs", { storyId, updatedArgs });
    return E.waitStory(since, storyId, timeoutMs);
  };
  E.reset = async (argNames, timeoutMs) => {
    await E.idle(timeoutMs);
    const storyId = currentId();
    const since = E.events.length;
    E.channel().emit("resetStoryArgs", argNames ? { storyId, argNames } : { storyId });
    return E.waitStory(since, storyId, timeoutMs);
  };

  // ------------------------------------------------------------ JSON values
  function isPlain(v) {
    const proto = Object.getPrototypeOf(v);
    return proto === Object.prototype || proto === null;
  }
  /** A JSON-safe copy: functions, elements and class instances are left out. */
  function jsonSafe(v, depth = 0) {
    if (v === null) return null;
    switch (typeof v) {
      case "boolean":
      case "string":
        return v;
      case "number":
        return Number.isFinite(v) ? v : undefined;
      case "object":
        if (depth > 6) return undefined;
        if (Array.isArray(v)) return v.map((x) => (x = jsonSafe(x, depth + 1)) === undefined ? null : x);
        if (!isPlain(v) || v.$$typeof) return undefined;
        {
          const out = {};
          for (const [k, x] of Object.entries(v)) {
            const s = jsonSafe(x, depth + 1);
            if (s !== undefined) out[k] = s;
          }
          return out;
        }
      default:
        return undefined;
    }
  }
  E.jsonSafe = jsonSafe;

  // ------------------------------------------------------------- identity
  const keys = new WeakMap();
  let nextKey = 0;
  /** A key per component object, stable for this page load. */
  function keyOf(c) {
    if (c === null || c === undefined) return null;
    if (typeof c === "string") return `tag:${c}`;
    if (typeof c !== "object" && typeof c !== "function") return `value:${String(c)}`;
    if (!keys.has(c)) keys.set(c, `${E.epoch}:${(nextKey += 1)}`);
    return keys.get(c);
  }
  function nameOf(c, depth = 0) {
    if (!c || depth > 4) return null;
    if (typeof c === "string") return c;
    const docgen = c.__docgenInfo && c.__docgenInfo.displayName;
    return (
      docgen ||
      (typeof c.displayName === "string" && c.displayName) ||
      (c.render && nameOf(c.render, depth + 1)) ||
      (c.type && nameOf(c.type, depth + 1)) ||
      (typeof c.name === "string" && c.name) ||
      (typeof c.__name === "string" && c.__name) ||
      null
    );
  }
  /** Survives a page reload, unlike keyOf: name plus the head of its source. */
  function fingerprintOf(c) {
    if (c === null || c === undefined) return null;
    if (typeof c === "string") return `tag:${c}`;
    let src = "";
    try {
      const fn = typeof c === "function" ? c : c.render || (c.type && (c.type.render || c.type)) || c.setup || c.render;
      src = typeof fn === "function" ? Function.prototype.toString.call(fn).slice(0, 400) : JSON.stringify(Object.keys(c));
    } catch {
      src = "";
    }
    let h = 0;
    for (let i = 0; i < src.length; i += 1) h = (Math.imul(h, 31) + src.charCodeAt(i)) | 0;
    return `${nameOf(c) || "?"}|${(h >>> 0).toString(16)}`;
  }
  E.keyOf = keyOf;
  E.nameOf = nameOf;

  // ----------------------------------------------------------------- meta
  function argTypeSafe(at) {
    const out = {};
    if (!at || typeof at !== "object") return out;
    if (at.type) {
      const t = typeof at.type === "string" ? { name: at.type } : at.type;
      out.type = { name: t.name };
      if (Array.isArray(t.value)) out.type.value = jsonSafe(t.value);
      if (typeof t.value === "string") out.type.value = t.value;
      if (t.required) out.type.required = true;
    }
    if (at.control !== undefined) {
      if (at.control === false) out.control = false;
      else if (typeof at.control === "string") out.control = { type: at.control };
      else if (at.control && typeof at.control === "object") {
        out.control = {};
        for (const k of ["type", "min", "max", "step", "disable"]) {
          if (at.control[k] !== undefined) out.control[k] = jsonSafe(at.control[k]);
        }
      }
    }
    if (Array.isArray(at.options)) out.options = jsonSafe(at.options).filter((o) => o !== null);
    if (at.mapping && typeof at.mapping === "object") out.mapping = true;
    if (at.action) out.action = typeof at.action === "string" ? at.action : true;
    const dv = jsonSafe(at.defaultValue);
    if (dv !== undefined) out.defaultValue = dv;
    const td = at.table && at.table.defaultValue;
    if (td && td.summary !== undefined) out.tableDefault = String(td.summary);
    if (at.table && at.table.disable) out.tableDisabled = true;
    for (const k of ["min", "max", "step"]) if (typeof at[k] === "number") out[k] = at[k];
    return out;
  }

  /** The current story, as far as the capture needs it. */
  E.meta = () => {
    const p = E.preview();
    const s = p && p.currentRender && p.currentRender.story;
    if (!s) return null;
    let args = {};
    try {
      args = (p.storyStoreValue.args.get(s.id)) || s.initialArgs || {};
    } catch {
      args = s.initialArgs || {};
    }
    const argTypes = {};
    for (const [k, v] of Object.entries(s.argTypes || {})) argTypes[k] = argTypeSafe(v);
    const functionArgs = Object.entries(args)
      .filter(([, v]) => typeof v === "function")
      .map(([k]) => k);
    const params = s.parameters || {};
    return {
      id: s.id,
      title: s.title,
      name: s.name,
      componentId: s.componentId || null,
      tags: Array.isArray(s.tags) ? s.tags : [],
      layout: typeof params.layout === "string" ? params.layout : null,
      play: typeof s.playFunction === "function",
      initialArgs: jsonSafe(s.initialArgs || {}) || {},
      initialArgCount: Object.keys(s.initialArgs || {}).length,
      args: jsonSafe(args) || {},
      argTypes,
      functionArgs,
      componentKey: keyOf(s.component),
      componentFingerprint: fingerprintOf(s.component),
      componentName: nameOf(s.component),
      epoch: E.epoch,
    };
  };

  // ------------------------------------------------------------ serializer
  const HTML_NS = "http://www.w3.org/1999/xhtml";
  const VOID = new Set([
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr",
  ]);
  // Elements that are not content: their sheets are rebuilt in <head>, the
  // rest does not survive without scripts.
  const SKIP = new Set(["script", "noscript", "style", "template", "title", "meta", "base"]);
  // Elements a decorator wraps a story in; anything else stops the
  // structural root search (§2.1).
  const WRAPPERS = new Set(["div", "span", "section", "main", "article", "aside", "center"]);

  const escText = (s) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/\u00a0/g, "&nbsp;");
  const escAttr = (s) => s.replace(/&/g, "&amp;").replace(/"/g, "&quot;").replace(/\u00a0/g, "&nbsp;");

  function b64(s) {
    const bytes = new TextEncoder().encode(s);
    let bin = "";
    for (const b of bytes) bin += String.fromCharCode(b);
    return btoa(bin).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
  }
  // URLs the capture copies are written as tokens; capture.mjs downloads
  // them and puts the asset's relative path in their place.
  const urlToken = (abs) => `\u0001U${b64(abs)}\u0002`;
  const sheetToken = (href, media) => `\u0001S${b64(JSON.stringify({ href, media }))}\u0002`;
  const importToken = (href) => `\u0001I${b64(href)}\u0002`;

  function absolute(raw, base) {
    try {
      return new URL(raw, base).href;
    } catch {
      return null;
    }
  }
  /** A URL to copy, as a token; data: and fragment-only URLs stay. */
  function copyUrl(raw, base) {
    const t = raw.trim();
    if (!t || t.startsWith("#") || /^data:/i.test(t) || /^blob:/i.test(t)) return t;
    const abs = absolute(t, base);
    if (!abs || !/^https?:|^file:/i.test(abs)) return t;
    const hash = abs.indexOf("#");
    return hash >= 0 ? urlToken(abs.slice(0, hash)) + abs.slice(hash) : urlToken(abs);
  }
  const CSS_URL = /url\(\s*(?:"((?:[^"\\]|\\.)*)"|'((?:[^'\\]|\\.)*)'|([^)"'\s]*))\s*\)/g;
  function unescapeCss(s) {
    return s.replace(/\\([0-9a-fA-F]{1,6})\s?|\\(.)/g, (_, hex, ch) => (hex ? String.fromCodePoint(parseInt(hex, 16)) : ch));
  }
  function rewriteCssUrls(text, base) {
    return text.replace(CSS_URL, (whole, dq, sq, bare) => {
      const raw = unescapeCss(dq ?? sq ?? bare ?? "");
      const out = copyUrl(raw, base);
      if (out === raw.trim() && !out.includes("\u0001")) return whole;
      return `url("${out.replace(/["\\]/g, "\\$&")}")`;
    });
  }
  E.rewriteCssUrls = rewriteCssUrls;

  // A declaration list with a blanked value (see "CSS sources" above). A
  // custom property may be empty (`--x: ;`, the space-toggle idiom), so
  // only a standard property's empty value is a blanked one.
  const BLANKED = /(?:^|;)\s*(?!--)[-a-zA-Z]+:\s*;/;
  const fetchedText = new Map(); // href -> text | null
  const blockIndexes = new Map(); // source text -> Map(selector key -> [bodies])

  function skipString(src, i) {
    const q = src[i];
    for (let j = i + 1; j < src.length; j += 1) {
      if (src[j] === "\\") j += 1;
      else if (src[j] === q || src[j] === "\n") return j + 1;
    }
    return src.length;
  }
  function selectorKey(sel) {
    return sel
      .replace(/\/\*[\s\S]*?\*\//g, "")
      .replace(/::?(before|after|first-line|first-letter)\b/gi, "::$1")
      .replace(/["'\s]/g, "")
      .toLowerCase();
  }
  /** Every block of a sheet's source by its prelude: what a style rule was written as. */
  function blocksOf(src) {
    let index = blockIndexes.get(src);
    if (index) return index;
    index = new Map();
    const stack = [];
    let start = 0;
    for (let i = 0; i < src.length; ) {
      const c = src[i];
      if (c === "/" && src[i + 1] === "*") {
        const e = src.indexOf("*/", i + 2);
        i = e < 0 ? src.length : e + 2;
        continue;
      }
      if (c === '"' || c === "'") {
        i = skipString(src, i);
        continue;
      }
      if (c === "\\") {
        i += 2;
        continue;
      }
      if (c === "{") {
        stack.push({ prelude: src.slice(start, i), open: i + 1 });
        start = i + 1;
      } else if (c === "}") {
        const b = stack.pop();
        if (b) {
          const key = selectorKey(b.prelude);
          if (key && !key.startsWith("@")) {
            if (!index.has(key)) index.set(key, []);
            index.get(key).push(src.slice(b.open, i));
          }
        }
        start = i + 1;
      } else if (c === ";") {
        start = i + 1;
      }
      i += 1;
    }
    blockIndexes.set(src, index);
    return index;
  }
  /** A block body's own declarations, nested rules left out. */
  function declarationsOf(body) {
    const out = [];
    let depth = 0;
    let start = 0;
    let i = 0;
    const push = (end) => {
      const d = body.slice(start, end).replace(/\/\*[\s\S]*?\*\//g, "").trim();
      if (d.includes(":")) out.push(d);
    };
    while (i < body.length) {
      const c = body[i];
      if (c === "/" && body[i + 1] === "*") {
        const e = body.indexOf("*/", i + 2);
        i = e < 0 ? body.length : e + 2;
        continue;
      }
      if (c === '"' || c === "'") {
        i = skipString(body, i);
        continue;
      }
      if (c === "(" || c === "[") depth += 1;
      else if (c === ")" || c === "]") depth -= 1;
      else if (c === "{" && depth === 0) {
        let d = 1;
        i += 1;
        while (i < body.length && d > 0) {
          if (body[i] === "{") d += 1;
          else if (body[i] === "}") d -= 1;
          i += 1;
        }
        start = i;
        continue;
      } else if (c === ";" && depth === 0) {
        push(i);
        start = i + 1;
      }
      i += 1;
    }
    push(body.length);
    return out;
  }
  function sourceOf(rule) {
    for (let r = rule; r; r = r.parentRule) if (insertedText.has(r)) return insertedText.get(r);
    const sheet = rule.parentStyleSheet;
    if (!sheet) return null;
    if (replacedText.has(sheet)) return replacedText.get(sheet);
    const owner = sheet.ownerNode;
    if (owner && owner.localName === "style" && owner.textContent.trim()) return owner.textContent;
    if (sheet.href && fetchedText.has(sheet.href)) return fetchedText.get(sheet.href);
    return null;
  }
  E.lostRules = 0;
  /** A style rule with its blanked shorthands written back from its source. */
  function recoverStyleRule(rule) {
    const src = sourceOf(rule);
    if (!src) return null;
    const bodies = (blocksOf(src).get(selectorKey(rule.selectorText)) || []).filter((b) => /var\(/i.test(b));
    if (!bodies.length) return null;
    const present = [];
    for (let i = 0; i < rule.style.length; i += 1) {
      const name = rule.style[i];
      if (rule.style.getPropertyValue(name) !== "") present.push(name);
    }
    let best = null;
    let bestScore = -1;
    for (const body of bodies) {
      const decls = declarationsOf(body);
      const names = new Set(decls.map((d) => d.slice(0, d.indexOf(":")).trim().toLowerCase()));
      const score = present.filter((n) => names.has(n)).length;
      if (score > bestScore) {
        best = decls;
        bestScore = score;
      }
    }
    let nested = "";
    if (rule.cssRules && rule.cssRules.length) nested = ` ${[...rule.cssRules].map((r) => r.cssText).join(" ")}`;
    return `${rule.selectorText} { ${best.join("; ")};${nested} }`;
  }
  const isStyleRule = (rule) => rule.type === 1 || rule.constructor.name === "CSSStyleRule";
  function blankedInside(rule) {
    if (isStyleRule(rule)) return BLANKED.test(rule.style.cssText);
    if (!rule.cssRules || rule.type === 7) return false;
    for (const r of rule.cssRules) if (blankedInside(r)) return true;
    return false;
  }
  function ruleText(rule, base) {
    if (isStyleRule(rule) && BLANKED.test(rule.style.cssText)) {
      const text = recoverStyleRule(rule);
      if (text === null) E.lostRules += 1;
      return rewriteCssUrls(text === null ? rule.cssText : text, base);
    }
    if (!isStyleRule(rule) && rule.cssRules && rule.type !== 7 && blankedInside(rule)) {
      const css = rule.cssText;
      const prelude = css.slice(0, css.indexOf("{")).trim();
      return `${prelude} {\n${[...rule.cssRules].map((r) => ruleText(r, base)).join("\n")}\n}`;
    }
    return rewriteCssUrls(rule.cssText, base);
  }
  /** Fetches the text of linked sheets that have blanked rules, for ruleText. */
  async function prepareSources() {
    const sheets = [];
    const add = (list) => {
      for (const sheet of list || []) {
        sheets.push(sheet);
        let rules = null;
        try {
          rules = sheet.cssRules;
        } catch {
          rules = null;
        }
        for (const r of rules || []) if (r.styleSheet) add([r.styleSheet]);
      }
    };
    add(document.styleSheets);
    for (const el of document.querySelectorAll("*")) if (el.shadowRoot) add(el.shadowRoot.styleSheets);
    for (const sheet of sheets) {
      if (!sheet.href || fetchedText.has(sheet.href)) continue;
      let rules;
      try {
        rules = sheet.cssRules;
      } catch {
        continue;
      }
      if (![...rules].some(blankedInside)) continue;
      try {
        const res = await fetch(sheet.href);
        fetchedText.set(sheet.href, res.ok ? await res.text() : null);
      } catch {
        fetchedText.set(sheet.href, null);
      }
    }
  }
  E.prepareSources = prepareSources;

  function wrapConditions(text, media, supports, layer) {
    let t = text;
    if (media && media !== "all") t = `@media ${media} {\n${t}\n}`;
    if (supports) t = `@supports ${supports} {\n${t}\n}`;
    if (layer !== null && layer !== undefined) t = `@layer${layer ? ` ${layer}` : ""} {\n${t}\n}`;
    return t;
  }
  /** The sheet's rules in order, imports inlined; null when unreadable. */
  function sheetText(sheet, base, depth = 0) {
    let rules;
    try {
      rules = sheet.cssRules;
    } catch {
      return null;
    }
    if (!rules) return null;
    const parts = [];
    for (const rule of rules) {
      if (rule.constructor.name === "CSSImportRule" || rule.type === 3) {
        const inner = rule.styleSheet;
        if (!inner || depth > 8) continue;
        const innerBase = inner.href || base;
        let text = sheetText(inner, innerBase, depth + 1);
        if (text === null) text = importToken(innerBase);
        const media = rule.media ? rule.media.mediaText : "";
        parts.push(wrapConditions(text, media, rule.supportsText || "", rule.layerName));
      } else {
        parts.push(ruleText(rule, base));
      }
    }
    // An HTML parser ends <style> at "</style", whatever the CSS means.
    return parts.join("\n").replace(/<\/(style)/gi, "<\\/$1");
  }
  E.sheetText = sheetText;

  function styleElement(sheet, base) {
    const href = sheet.href;
    const media = sheet.media ? sheet.media.mediaText : "";
    const text = sheetText(sheet, href || base);
    if (text === null) return href ? sheetToken(href, media) : "";
    return `<style>${wrapConditions(text, media, "", null)}</style>`;
  }
  const ownSheet = (sheet) => {
    const owner = sheet.ownerNode;
    return owner && owner.nodeType === 1 && owner.hasAttribute("data-eldur-capture");
  };

  /** The element the story renders into: #storybook-root (#root before 7.0). */
  E.container = () =>
    document.getElementById("storybook-root") || document.getElementById("root") || document.body;

  function isStorybookOwn(el) {
    if (el.id && el.id.startsWith("storybook-")) return true;
    const cls = typeof el.className === "string" ? el.className : "";
    return /(^|\s)sb-/.test(cls);
  }
  /** Body children the snapshot keeps: the story's root and any portal. */
  function bodyContent(container) {
    if (container === document.body) return [...document.body.children];
    return [...document.body.children].filter(
      (el) => el === container || (!isStorybookOwn(el) && !SKIP.has(el.localName) && !isSheetLink(el)),
    );
  }
  function isSheetLink(el) {
    return el.localName === "link" && /(^|\s)stylesheet(\s|$)/i.test(el.getAttribute("rel") || "");
  }
  function skipped(el) {
    const tag = el.localName;
    if (SKIP.has(tag) || isSheetLink(el)) return true;
    if (tag === "source" && el.parentElement && el.parentElement.localName === "picture") return true;
    return false;
  }
  function contentChildren(parent) {
    return [...parent.children].filter((el) => !skipped(el));
  }
  function hasText(parent) {
    for (const n of parent.childNodes) if (n.nodeType === 3 && n.data.trim()) return true;
    return false;
  }

  /** Attributes as written in the snapshot, form state included. */
  function attributesOf(el, base) {
    const tag = el.localName;
    const html = el.namespaceURI === HTML_NS;
    const out = [];
    const set = (name, value) => {
      const i = out.findIndex(([n]) => n === name);
      if (i >= 0) out[i] = [name, value];
      else out.push([name, value]);
    };
    const drop = (name) => {
      const i = out.findIndex(([n]) => n === name);
      if (i >= 0) out.splice(i, 1);
    };
    for (const a of el.attributes) {
      const name = a.name;
      if (/^on/i.test(name) || name.startsWith("data-eldur-") || name === "nonce") continue;
      let value = a.value;
      if ((name === "href" || name === "xlink:href") && /^\s*javascript:/i.test(value)) continue;
      if (name === "style") value = rewriteCssUrls(value, base);
      out.push([name, value]);
    }
    if (html && tag === "img") {
      const src = el.currentSrc || el.getAttribute("src");
      if (src) set("src", copyUrl(src, base));
      drop("srcset");
      drop("sizes");
      drop("loading");
    } else if (html && tag === "input") {
      const type = (el.getAttribute("type") || "text").toLowerCase();
      if (type === "image" && el.getAttribute("src")) set("src", copyUrl(el.getAttribute("src"), base));
      if (type === "checkbox" || type === "radio") {
        if (el.checked) set("checked", "");
        else drop("checked");
        if (type === "checkbox" && el.indeterminate) set("indeterminate", "");
      } else if (type !== "file") {
        if (el.value !== "" || el.hasAttribute("value")) set("value", el.value);
      }
    } else if (html && tag === "option") {
      if (el.selected) set("selected", "");
      else drop("selected");
    } else if (html && tag === "video" && el.getAttribute("poster")) {
      set("poster", copyUrl(el.getAttribute("poster"), base));
    } else if (!html && (tag === "image" || tag === "use" || tag === "feImage")) {
      for (const name of ["href", "xlink:href"]) {
        const v = el.getAttribute(name);
        if (v && !v.startsWith("#")) set(name, copyUrl(v, base));
      }
    }
    if (html && (tag === "a" || tag === "area" || tag === "iframe" || tag === "video" || tag === "audio")) {
      for (const name of ["href", "src"]) {
        const v = el.getAttribute(name);
        if (v && tag !== "a" && tag !== "area" && name === "href") continue;
        if (v && !v.startsWith("#") && !/^\s*javascript:/i.test(v)) {
          const abs = absolute(v, base);
          if (abs) set(name, abs);
        }
      }
    }
    return out;
  }

  /**
   * Numbers and serializes what the snapshot keeps. With out === null it
   * only numbers, which the action probe uses to name the same elements.
   */
  function walk(out) {
    const ids = new Map();
    let n = 0;
    const base = document.baseURI;
    const number = (el) => {
      const id = `n${n}`;
      n += 1;
      ids.set(el, id);
      return id;
    };
    const open = (el, id) => {
      if (!out) return;
      let s = `<${el.localName} data-eldur-node="${id}"`;
      for (const [name, value] of attributesOf(el, base)) {
        s += value === "" && name !== "value" && name !== "alt" ? ` ${name}` : ` ${name}="${escAttr(value)}"`;
      }
      out.push(`${s}>`);
    };
    const shadowStyles = (root) => {
      if (!out) return;
      for (const sheet of root.adoptedStyleSheets || []) {
        const text = sheetText(sheet, base);
        if (text) out.push(`<style>${text}</style>`);
      }
    };
    const element = (el, inShadow) => {
      if (skipped(el)) {
        // Inside a shadow tree a sheet stays where it is: it is scoped there.
        if (inShadow && out && (el.localName === "style" || isSheetLink(el)) && el.sheet) {
          out.push(styleElement(el.sheet, base));
        }
        return;
      }
      const id = number(el);
      open(el, id);
      const tag = el.localName;
      if (VOID.has(tag) && el.namespaceURI === HTML_NS) return;
      if (el.shadowRoot) {
        if (out) {
          out.push(
            `<template shadowrootmode="${el.shadowRoot.mode}"${el.shadowRoot.delegatesFocus ? " shadowrootdelegatesfocus" : ""}>`,
          );
        }
        children(el.shadowRoot, true);
        shadowStyles(el.shadowRoot);
        if (out) out.push("</template>");
      }
      if (tag === "textarea" && el.namespaceURI === HTML_NS) {
        if (out) out.push(escText(el.value));
      } else if (tag !== "iframe") {
        children(el, inShadow);
      }
      if (out) out.push(`</${tag}>`);
    };
    const children = (parent, inShadow) => {
      for (const node of parent.childNodes) {
        if (node.nodeType === 1) element(node, inShadow);
        else if (node.nodeType === 3 && out) out.push(escText(node.data));
      }
    };

    const root = document.documentElement;
    const container = E.container();
    if (out && document.doctype) out.push("<!DOCTYPE html>");
    const htmlId = number(root);
    open(root, htmlId);
    const head = document.head;
    const headId = head ? number(head) : null;
    if (out) {
      out.push(`<head${headId ? ` data-eldur-node="${headId}"` : ""}><meta charset="utf-8">`);
      for (const sheet of document.styleSheets) {
        if (sheet.disabled || ownSheet(sheet)) continue;
        out.push(styleElement(sheet, base));
      }
      for (const sheet of document.adoptedStyleSheets || []) {
        const text = sheetText(sheet, base);
        if (text) out.push(`<style>${text}</style>`);
      }
      out.push("</head>");
    }
    const body = document.body;
    const bodyId = number(body);
    open(body, bodyId);
    if (container === body) {
      children(body, false);
    } else {
      for (const el of bodyContent(container)) element(el, false);
    }
    if (out) out.push("</body></html>");
    return { ids, container };
  }

  function rectOf(el) {
    const r = el.getBoundingClientRect();
    return { x: r.x, y: r.y, width: r.width, height: r.height };
  }
  function signature(el, base) {
    return `${el.localName}${attributesOf(el, base)
      .map(([k, v]) => ` ${k}=${JSON.stringify(v)}`)
      .sort()
      .join("")}`;
  }
  /** The chain of only children below the container (§2.1). */
  function spineOf(container, ids) {
    const spine = [];
    const base = document.baseURI;
    let cur = container;
    for (let depth = 0; depth < 64; depth += 1) {
      const kids = contentChildren(cur);
      if (kids.length !== 1 || hasText(cur)) break;
      const el = kids[0];
      const single = contentChildren(el).length === 1 && !hasText(el) && !el.shadowRoot;
      spine.push({
        node: ids.get(el),
        tag: el.localName,
        sig: signature(el, base),
        wrapper: WRAPPERS.has(el.localName) && !el.hasAttribute("role") && !el.hasAttribute("tabindex"),
        single,
      });
      cur = el;
    }
    return spine;
  }

  // ---------------------------------------------------------------- roots
  function hostRootFiber(container) {
    const key = Object.keys(container).find((k) => k.startsWith("__reactContainer$"));
    if (key) {
      const f = container[key];
      return (f && f.stateNode && f.stateNode.current) || f || null;
    }
    const legacy = container._reactRootContainer;
    const internal = legacy && (legacy._internalRoot || legacy);
    return (internal && internal.current) || null;
  }
  function firstHost(fiber) {
    const stack = [fiber];
    let guard = 0;
    while (stack.length && guard < 100000) {
      guard += 1;
      const f = stack.pop();
      if (typeof f.type === "string" && f.stateNode instanceof Element) return f.stateNode;
      if (f !== fiber && f.sibling) stack.push(f.sibling);
      if (f.child) stack.push(f.child);
    }
    return null;
  }
  /**
   * React: for each component type, its outermost instance's first host
   * element; the instance of the story's component; and the outermost
   * instance whose props carry every primitive arg (Primer's stories name no
   * component, but their render passes the args to it).
   */
  function reactRoots(container, ids, component, args) {
    const hostRoot = hostRootFiber(container);
    if (!hostRoot) return null;
    const prim = Object.entries(args || {}).filter(
      ([, v]) => v !== null && ["string", "number", "boolean"].includes(typeof v),
    );
    const types = [];
    const seen = new Set();
    let componentMatch = null;
    let propsMatch = null;
    const stack = [hostRoot];
    let guard = 0;
    while (stack.length && guard < 200000) {
      guard += 1;
      const f = stack.pop();
      if (f.sibling && f !== hostRoot) stack.push(f.sibling);
      if (f.child) stack.push(f.child);
      const t = f.elementType || f.type;
      if (!t || typeof t === "string" || f.tag === 3) continue;
      if (typeof t !== "function" && typeof t !== "object") continue;
      const key = keyOf(t);
      const wantComponent = component && !componentMatch && (f.elementType === component || f.type === component);
      const props = f.memoizedProps;
      const wantProps =
        !propsMatch &&
        prim.length > 0 &&
        props &&
        typeof props === "object" &&
        prim.every(([k, v]) => Object.is(props[k], v));
      if (!seen.has(key) || wantComponent || wantProps) {
        const host = firstHost(f);
        const node = host && ids.get(host);
        if (node) {
          if (!seen.has(key) && types.length < 300) {
            seen.add(key);
            types.push({ type: key, node, name: nameOf(t) });
          }
          if (wantComponent) componentMatch = { node, type: key };
          if (wantProps) propsMatch = { node, type: key, name: nameOf(t) };
        }
      }
    }
    return { types, componentMatch, propsMatch };
  }
  function vueRoot(container, ids, component) {
    if (!component || typeof component !== "object") return null;
    for (const el of container.querySelectorAll("*")) {
      let inst = el.__vueParentComponent;
      let found = null;
      while (inst) {
        if (inst.type === component) found = inst;
        inst = inst.parent;
      }
      if (found) {
        let r = found.subTree && found.subTree.el;
        while (r && r.nodeType !== 1) r = r.nextSibling;
        if (r && ids.has(r)) return ids.get(r);
      }
    }
    return null;
  }
  function angularRoot(container, ids, component) {
    const ng = window.ng;
    if (!component || !ng || typeof ng.getComponent !== "function") return null;
    for (const el of container.querySelectorAll("*")) {
      let inst = null;
      try {
        inst = ng.getComponent(el);
      } catch {
        inst = null;
      }
      if (inst && inst.constructor === component && ids.has(el)) return ids.get(el);
    }
    return null;
  }
  function customElementRoot(container, ids, component) {
    if (typeof component !== "string") return null;
    const el = container.querySelector(component.toLowerCase());
    return el && ids.has(el) ? ids.get(el) : null;
  }

  function currentComponentAndArgs(opts) {
    if (opts && "component" in opts) return { component: opts.component, args: opts.args || {} };
    const p = E.preview();
    const s = p && p.currentRender && p.currentRender.story;
    if (!s) return { component: null, args: {} };
    let args = s.initialArgs || {};
    try {
      args = p.storyStoreValue.args.get(s.id) || args;
    } catch {
      // keep initialArgs
    }
    return { component: s.component, args };
  }

  /**
   * The current rendering as an HTML document plus what capture.mjs needs to
   * choose its root: the spine, the runtime's own answers, and boxes.
   * opts.component / opts.args stand in for the story's (tests).
   */
  E.snapshot = async (opts) => {
    await prepareSources();
    E.lostRules = 0;
    const out = [];
    const { ids, container } = walk(out);
    const { component, args } = currentComponentAndArgs(opts);
    const containerNode = ids.get(container) || null;
    const spine = spineOf(container, ids);
    const react = reactRoots(container, ids, component, args);
    const runtime = {
      react,
      vue: vueRoot(container, ids, component),
      angular: angularRoot(container, ids, component),
      customElement: customElementRoot(container, ids, component),
    };
    const want = new Set([containerNode, ...spine.map((s) => s.node)]);
    if (react) {
      for (const t of react.types) want.add(t.node);
      if (react.componentMatch) want.add(react.componentMatch.node);
      if (react.propsMatch) want.add(react.propsMatch.node);
    }
    for (const k of ["vue", "angular", "customElement"]) if (runtime[k]) want.add(runtime[k]);
    const rects = {};
    for (const [el, id] of ids) if (want.has(id)) rects[id] = rectOf(el);
    const display = {};
    for (const [el, id] of ids) if (want.has(id)) display[id] = getComputedStyle(el).display;
    return { html: out.join(""), containerNode, spine, runtime, rects, display, nodeCount: ids.size, lostRules: E.lostRules };
  };

  /** What a trial compares: the story's DOM, portals included. */
  E.contentSignature = () => {
    const container = E.container();
    return bodyContent(container)
      .map((el) => el.outerHTML)
      .join("\n");
  };

  /** Lets fonts, images and late renders finish, then two frames (as render_html.mjs). */
  E.settle = async (maxMs = 3000) => {
    injectMotionStyle();
    const start = performance.now();
    if (document.fonts && document.fonts.ready) await Promise.race([document.fonts.ready, delay(maxMs)]);
    while (performance.now() - start < maxMs) {
      if ([...document.images].every((i) => i.complete)) break;
      await delay(25);
    }
    let prev = E.contentSignature();
    for (let i = 0; i < 40 && performance.now() - start < maxMs; i += 1) {
      await frame();
      await delay(20);
      const cur = E.contentSignature();
      if (cur === prev) break;
      prev = cur;
    }
    if (document.fonts && document.fonts.ready) await Promise.race([document.fonts.ready, delay(maxMs)]);
    await frame();
    await frame();
  };

  // --------------------------------------------------------------- actions
  const INTERACTIVE = "button,a,input,select,textarea,summary,label,[role],[tabindex],[contenteditable]";
  function paramKind(v) {
    if (v === null) return "null";
    if (typeof v === "object") {
      if (v instanceof Event || ("nativeEvent" in v && "target" in v)) return "event";
      if (Array.isArray(v)) return "array";
      if (v instanceof Element) return "element";
      return "object";
    }
    return typeof v;
  }
  function centre(el) {
    const r = el.getBoundingClientRect();
    return { clientX: r.x + r.width / 2, clientY: r.y + r.height / 2 };
  }
  function eventsFor(el) {
    const plan = [
      { event: "pointerdown" },
      { event: "mousedown" },
      { event: "pointerup" },
      { event: "mouseup" },
      { event: "click" },
      { event: "mouseover" },
      { event: "mouseout" },
      { event: "focus" },
      { event: "blur" },
      { event: "keydown", key: "Enter" },
      { event: "keyup", key: "Enter" },
      { event: "keydown", key: " " },
      { event: "keydown", key: "Escape" },
    ];
    const tag = el.localName;
    if (tag === "input" || tag === "textarea" || tag === "select" || el.isContentEditable) {
      plan.push({ event: "input" }, { event: "change" });
    }
    if (tag === "form") plan.push({ event: "submit" });
    return plan;
  }
  const valueSetter = (el) => {
    const proto = el.localName === "textarea" ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
    return Object.getOwnPropertyDescriptor(proto, "value").set;
  };
  function dispatch(el, step) {
    const init = { bubbles: true, cancelable: true, composed: true, view: window, ...centre(el) };
    switch (step.event) {
      case "pointerdown":
      case "pointerup":
        el.dispatchEvent(
          new PointerEvent(step.event, { ...init, pointerId: 1, pointerType: "mouse", isPrimary: true, button: 0, buttons: step.event === "pointerdown" ? 1 : 0 }),
        );
        break;
      case "mousedown":
      case "mouseup":
        el.dispatchEvent(new MouseEvent(step.event, { ...init, button: 0, buttons: step.event === "mousedown" ? 1 : 0 }));
        break;
      case "click":
        // HTMLElement.click() leaves a disabled control alone, as a user's would.
        if (typeof el.click === "function") el.click();
        else el.dispatchEvent(new MouseEvent("click", { ...init, button: 0 }));
        break;
      case "mouseover":
        el.dispatchEvent(new MouseEvent("mouseover", { ...init, relatedTarget: document.body }));
        el.dispatchEvent(new MouseEvent("mouseenter", { ...init, bubbles: false, relatedTarget: document.body }));
        break;
      case "mouseout":
        el.dispatchEvent(new MouseEvent("mouseout", { ...init, relatedTarget: document.body }));
        el.dispatchEvent(new MouseEvent("mouseleave", { ...init, bubbles: false, relatedTarget: document.body }));
        break;
      case "focus":
        if (typeof el.focus === "function") el.focus({ preventScroll: true });
        break;
      case "blur":
        if (typeof el.blur === "function") el.blur();
        break;
      case "keydown":
      case "keyup":
        el.dispatchEvent(new KeyboardEvent(step.event, { ...init, key: step.key, code: step.key === " " ? "Space" : step.key }));
        break;
      case "input":
        if (el.localName === "select") {
          if (el.options.length > 1) el.selectedIndex = (el.selectedIndex + 1) % el.options.length;
        } else if (el.localName === "input" || el.localName === "textarea") {
          const type = (el.getAttribute("type") || "text").toLowerCase();
          if (type !== "checkbox" && type !== "radio" && type !== "file") {
            valueSetter(el).call(el, type === "number" || type === "range" ? "42" : "Eldur");
          }
        } else if (el.isContentEditable) {
          el.textContent = "Eldur";
        }
        el.dispatchEvent(new InputEvent("input", { bubbles: true, composed: true, data: "Eldur" }));
        break;
      case "change":
        el.dispatchEvent(new Event("change", { bubbles: true }));
        break;
      case "submit":
        el.dispatchEvent(new SubmitEvent("submit", { bubbles: true, cancelable: true }));
        break;
      default:
        break;
    }
  }
  function composedContains(outer, inner) {
    for (let n = inner; n; n = n.parentNode || (n instanceof ShadowRoot ? n.host : null)) {
      if (n === outer) return true;
    }
    return false;
  }

  /**
   * §0.5: puts a recorder in place of each named arg, fires events at the
   * story's elements and reports which element fires which arg. Only the
   * outermost element of a nested chain is kept: clicking a button's label
   * bubbles to the button, whose handler it is.
   */
  E.probeActions = async (argNames, opts = {}) => {
    const timeoutMs = opts.timeoutMs || 15000;
    const maxElements = opts.maxElements || 300;
    const counts = {};
    const params = {};
    const recorders = {};
    for (const name of argNames) {
      counts[name] = 0;
      recorders[name] = function eldurRecorder(...a) {
        counts[name] += 1;
        if (!params[name]) params[name] = a.map(paramKind);
      };
    }
    E.onAction = (name) => {
      if (name in counts) counts[name] += 1;
    };
    const injected = await E.update(recorders, timeoutMs);
    if (!injected.ok) {
      E.onAction = null;
      return { error: injected };
    }
    await E.settle();
    const { ids, container } = walk(null);
    const inStory = (el) => el !== container && el !== document.body && el !== document.documentElement && el !== document.head && bodyContent(container).some((top) => composedContains(top, el));
    const all = [...ids.keys()].filter(inStory);
    // Interactive elements first, in case the cap cuts the list.
    const interactive = all.filter((el) => el.matches && el.matches(INTERACTIVE));
    const rest = all.filter((el) => !interactive.includes(el));
    const elements = [...interactive, ...rest].slice(0, maxElements);
    const stop = (e) => e.preventDefault();
    const originalOpen = window.open;
    window.addEventListener("click", stop);
    window.addEventListener("auxclick", stop);
    window.addEventListener("submit", stop);
    window.open = () => null;
    const hits = [];
    try {
      for (const el of elements) {
        for (const step of eventsFor(el)) {
          if (!el.isConnected) break;
          const before = { ...counts };
          try {
            dispatch(el, step);
          } catch {
            continue;
          }
          await delay(0);
          for (const name of argNames) {
            if (counts[name] > before[name]) hits.push({ arg: name, event: step.event, key: step.key, el });
          }
        }
      }
    } finally {
      window.removeEventListener("click", stop);
      window.removeEventListener("auxclick", stop);
      window.removeEventListener("submit", stop);
      window.open = originalOpen;
      E.onAction = null;
      if (document.activeElement && document.activeElement.blur) document.activeElement.blur();
    }
    const kept = hits.filter(
      (h) =>
        !hits.some(
          (o) => o !== h && o.arg === h.arg && o.event === h.event && o.key === h.key && o.el !== h.el && composedContains(o.el, h.el),
        ),
    );
    const actions = [];
    for (const h of kept) {
      const a = { arg: h.arg, event: h.event, node: ids.get(h.el) };
      if (h.key) a.key = h.key;
      if (!actions.some((x) => x.arg === a.arg && x.event === a.event && x.node === a.node && x.key === a.key)) actions.push(a);
    }
    return { actions, params, probed: elements.length, of: all.length };
  };
})();
