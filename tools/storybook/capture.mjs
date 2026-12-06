#!/usr/bin/env node
// Captures a Storybook's components for Eldur: drives the Storybook's own
// preview (iframe.html) in headless Chromium and writes snapshots, args and
// probed actions as described in docs/design/storybook.md §2 and in
// tools/storybook/README.md.
//
//   node tools/storybook/capture.mjs <storybook-url-or-static-dir> -o <capture-dir>
//     [--components <name,...>] [--stories <id,...>]
//     [--max-samples-per-component 64] [--viewport 1280x800]

import { existsSync, readFileSync, statSync } from "node:fs";
import { mkdir, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { parseArgs } from "node:util";

import { loadPlaywright } from "../visual/playwright.mjs";
import { AssetStore, MAX_ASSET_BYTES } from "./assets.mjs";
import { serveStatic } from "./serve.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
export const INPAGE_SOURCE = readFileSync(path.join(HERE, "inpage.js"), "utf8");
export const FORMAT_VERSION = 1;

const USAGE = `usage: node tools/storybook/capture.mjs <storybook-url-or-static-dir> -o <capture-dir>
         [--components <name,...>] [--stories <id,...>]
         [--max-samples-per-component 64] [--viewport 1280x800]
         [--no-shared-sheets] [--pairs <json-or-file>] [--timeout-ms 15000]
         [--max-asset-mb 64] [--quiet]

Drives the Storybook's preview in headless Chromium and writes capture.json,
stories/, samples/ and assets/ to the capture directory (see
tools/storybook/README.md). A static build directory is served on a loopback
port for the run. Each rebuilt sheet is stored once, in assets/, and linked;
--no-shared-sheets puts a <style> per sheet in every snapshot instead.
--pairs takes [{"component": "Button", "args": ["a", "b"]}, ...] (the
capture-requests.json eldur storybook writes, or a path to it) and adds
samples of each pair's arg value combinations. An image, font or sheet
larger than --max-asset-mb is left out, with a failure.`;

// ------------------------------------------------------------- arg kinds

const EXPLORED = new Set(["boolean", "enum", "string", "number"]);

/** §2.2's kind of an argType, from what inpage.js read of it. */
export function kindOf(name, at, meta) {
  const typeName = at.type && at.type.name;
  const control = at.control && at.control.type;
  if (at.action || typeName === "function" || meta.functionArgs.includes(name)) return "action";
  if (Array.isArray(at.options) && at.options.length > 0) return "enum";
  if (typeName === "enum" && Array.isArray(at.type.value) && at.type.value.length > 0) return "enum";
  if (control === "boolean" || typeName === "boolean") return "boolean";
  if (control === "text" || typeName === "string") return "string";
  if (control === "number" || control === "range" || typeName === "number") return "number";
  if (control === "color") return "color";
  if (control === "date") return "date";
  if (typeName === "array") return "array";
  if (typeName === "other" && /node|element|jsx|vnode|slot/i.test(String(at.type.value || ""))) return "node";
  if (typeName || control) return "object";
  const value = meta.args[name];
  if (typeof value === "boolean") return "boolean";
  if (typeof value === "string") return "string";
  if (typeof value === "number") return "number";
  return "object";
}

/** A docs table default ("\"primary\"", "false", "'lg'") as a value. */
export function parseSummary(summary) {
  if (summary === undefined) return undefined;
  const s = String(summary).trim();
  try {
    return JSON.parse(s);
  } catch {
    const quoted = /^'(.*)'$/s.exec(s);
    if (quoted) return quoted[1];
    return undefined;
  }
}

const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);

/** Each argType's kind, options, base value, and the values to explore. */
export function argPlan(meta) {
  const plan = [];
  const names = [...Object.keys(meta.argTypes)];
  for (const fn of meta.functionArgs) if (!names.includes(fn)) names.push(fn);
  for (const name of names) {
    const at = meta.argTypes[name] || {};
    const kind = kindOf(name, at, meta);
    const options =
      kind !== "enum" ? undefined : Array.isArray(at.options) && at.options.length ? at.options : at.type.value;
    let base = meta.args[name];
    let baseFrom = "args";
    if (base === undefined && kind !== "action") {
      base = at.defaultValue !== undefined ? at.defaultValue : parseSummary(at.tableDefault);
      baseFrom = base === undefined ? null : "default";
    }
    if (kind === "enum" && base !== undefined && !options.some((o) => same(o, base))) {
      // A default that is not one of the options (a docs summary such as
      // "Size.md") says nothing about which option renders.
      if (baseFrom === "default") {
        base = undefined;
        baseFrom = null;
      }
    }
    let values = [];
    if (kind === "boolean") values = [!(base === true)];
    else if (kind === "enum") values = options.filter((o) => !same(o, base));
    else if (kind === "string") values = [`Eldur·probe·${name}`];
    else if (kind === "number") {
      const b = typeof base === "number" ? base : 0;
      const min = at.control && typeof at.control.min === "number" ? at.control.min : at.min;
      const max = at.control && typeof at.control.max === "number" ? at.control.max : at.max;
      const clamp = (v) => Math.min(typeof max === "number" ? max : v, Math.max(typeof min === "number" ? min : v, v));
      values = [...new Set([clamp(b + 1), clamp(b * 2 + 3)])].filter((v) => v !== b);
    }
    plan.push({ name, at, kind, options, base, baseFrom, values });
  }
  return plan;
}

function argTypesJson(plan) {
  const out = {};
  for (const p of plan) {
    const e = { kind: p.kind };
    if (p.options) e.options = p.options;
    if (p.base !== undefined && p.kind !== "action") e.default = p.base;
    const at = p.at;
    if (at.control !== undefined) e.control = at.control === false ? false : at.control.type ?? null;
    if (at.type && at.type.name) e.type = at.type.name;
    const min = at.control && typeof at.control.min === "number" ? at.control.min : at.min;
    const max = at.control && typeof at.control.max === "number" ? at.control.max : at.max;
    if (typeof min === "number") e.min = min;
    if (typeof max === "number") e.max = max;
    if (at.mapping) e.mapped = true;
    out[p.name] = e;
  }
  return out;
}

// ------------------------------------------------------------- the index

function pascal(segment) {
  return segment
    .split(/[^A-Za-z0-9]+/)
    .filter(Boolean)
    .map((w) => w[0].toUpperCase() + w.slice(1))
    .join("");
}
const lastSegment = (title) => title.split("/").pop().trim();

/** Story entries of index.json (v4/v5) or stories.json (v3). */
export function storyEntries(index) {
  const raw = index.entries || index.stories || {};
  return Object.values(raw)
    .filter((e) => (e.type ? e.type === "story" : !(e.parameters && e.parameters.docsOnly)))
    .map((e) => ({ id: e.id, title: e.title || e.kind, name: e.name, exportName: e.exportName, tags: e.tags || [], componentPath: e.componentPath }));
}

// The names a Storybook gives the story meant for trying args, best first.
// A story with more args is not a better one to vary: Carbon's
// IconButtonWithBadge has more than its Default, and is a variant.
const ARGS_STORY_NAMES = [["playground"], ["default"], ["primary", "basic"]];

/**
 * The args story among `candidates` (stories whose args drive them, each
 * `{ name, exportName, argCount }`): a conventional name first, then the
 * most args, then the first. Returns the chosen candidate or null.
 */
export function chooseArgsStory(candidates) {
  const rank = (c) => {
    const names = [c.name, c.exportName].filter(Boolean).map((n) => String(n).toLowerCase().replace(/[\s_-]+/g, ""));
    const i = ARGS_STORY_NAMES.findIndex((group) => group.some((g) => names.includes(g)));
    return i < 0 ? ARGS_STORY_NAMES.length : i;
  };
  let best = null;
  for (const c of candidates) {
    if (!best || rank(c) < rank(best) || (rank(c) === rank(best) && c.argCount > best.argCount)) best = c;
  }
  return best;
}

/**
 * The entries to visit. A --components name matches a title (whole, or
 * its last segment, or that segment in PascalCase; case aside) and pulls in the titles
 * below a matching one; those are kept only if they turn out to be the
 * same component (decided after grouping, see keepGroups).
 */
export function selectEntries(entries, { components, stories }) {
  let selected = entries.map((e) => ({ ...e, exact: true }));
  if (stories && stories.length) selected = selected.filter((e) => stories.includes(e.id));
  if (components && components.length) {
    // Case aside, as a person types `--components button` for `Button`.
    const same = (a, b) => a.toLowerCase() === b.toLowerCase();
    const matches = (title, c) => same(title, c) || same(lastSegment(title), c) || same(pascal(lastSegment(title)), c);
    const exactTitles = new Set(selected.filter((e) => components.some((c) => matches(e.title, c))).map((e) => e.title));
    selected = selected
      .filter((e) => exactTitles.has(e.title) || [...exactTitles].some((t) => e.title.startsWith(`${t}/`)))
      .map((e) => ({ ...e, exact: exactTitles.has(e.title) }));
  }
  return selected;
}

// ------------------------------------------------------------- grouping

/**
 * Stories by component: identity within a page load (inpage.js's WeakMap
 * key), a fingerprint across reloads, the title when the story names none.
 */
export function groupStories(visited) {
  const groups = [];
  const byKey = new Map();
  const byPrint = new Map();
  const byTitle = new Map();
  for (const v of visited) {
    const m = v.meta;
    let g = null;
    if (m.componentKey) {
      g = byKey.get(m.componentKey) || null;
      if (!g && m.componentFingerprint) {
        const cand = byPrint.get(m.componentFingerprint);
        if (cand && !cand.epochs.has(m.epoch)) g = cand;
      }
    } else {
      g = byTitle.get(v.entry.title) || null;
    }
    if (!g) {
      g = { titleOnly: !m.componentKey, epochs: new Set(), stories: [], names: [], titles: [] };
      groups.push(g);
    }
    g.stories.push(v);
    g.epochs.add(m.epoch);
    if (!g.titles.includes(v.entry.title)) g.titles.push(v.entry.title);
    if (m.componentName) g.names.push(m.componentName);
    if (m.componentKey) {
      byKey.set(m.componentKey, g);
      if (m.componentFingerprint) byPrint.set(m.componentFingerprint, g);
    } else {
      byTitle.set(v.entry.title, g);
    }
  }
  // A title-only group below another group's title is that component's
  // (Primer's Components/Button/Features under Components/Button).
  for (const g of [...groups]) {
    if (!g.titleOnly) continue;
    const parent = groups
      .filter((o) => o !== g)
      .map((o) => ({ o, t: o.titles.filter((t) => g.titles.every((gt) => gt.startsWith(`${t}/`))) }))
      .filter((x) => x.t.length > 0)
      .sort((a, b) => Math.min(...a.t.map((t) => t.length)) - Math.min(...b.t.map((t) => t.length)))[0];
    if (parent) {
      parent.o.stories.push(...g.stories);
      for (const t of g.titles) if (!parent.o.titles.includes(t)) parent.o.titles.push(t);
      groups.splice(groups.indexOf(g), 1);
    }
  }
  for (const g of groups) {
    const shortest = [...g.titles].sort((a, b) => a.length - b.length)[0];
    g.name = g.names[0] || pascal(lastSegment(shortest)) || "Component";
  }
  return groups;
}

// ------------------------------------------------------------- roots

/** The level the structural search stops at for a set of renderings (§2.1). */
export function structuralLevel(spines) {
  if (spines.length === 0) return 0;
  for (let i = 0; ; i += 1) {
    const els = spines.map((s) => s[i]);
    if (els.some((e) => !e)) return i;
    if (els.some((e) => e.sig !== els[0].sig)) return i;
    if (els.some((e) => !e.wrapper || !e.single)) return i;
  }
}

/** The structural root of one rendering, given the component's level and reference spine. */
export function structuralRoot(spine, level, ref) {
  let i = 0;
  while (i < level && spine[i] && spine[i].wrapper && spine[i].single && ref[i] && spine[i].sig === ref[i].sig) i += 1;
  return spine[i] ? spine[i].node : null;
}

function runtimeRoot(snap) {
  const r = snap.runtime;
  if (r.react && r.react.componentMatch) return { node: r.react.componentMatch.node, via: "react-fiber" };
  if (r.vue) return { node: r.vue, via: "vue" };
  if (r.angular) return { node: r.angular, via: "angular" };
  if (r.customElement) return { node: r.customElement, via: "custom-element" };
  return null;
}

function rootOf(snap, level, ref) {
  const rt = runtimeRoot(snap);
  if (rt) return rt;
  const node = structuralRoot(snap.spine, level, ref);
  if (node) return { node, via: "structural" };
  return { node: snap.containerNode, via: "container" };
}

export function markRoot(html, node) {
  if (!node) return html;
  const attr = `data-eldur-node="${node}"`;
  const i = html.indexOf(`${attr}`);
  if (i < 0) return html;
  // The attribute's closing quote keeps n1 from matching n12.
  return `${html.slice(0, i + attr.length)} data-eldur-root${html.slice(i + attr.length)}`;
}

// ------------------------------------------------------------- driver

function parseViewport(s) {
  const m = /^(\d+)x(\d+)$/.exec(String(s).trim());
  if (!m) throw new Error(`--viewport takes WIDTHxHEIGHT, not ${s}`);
  return { width: Number(m[1]), height: Number(m[2]) };
}

function storybookBase(source) {
  const u = new URL(source);
  u.search = "";
  u.hash = "";
  u.pathname = u.pathname.replace(/(index|iframe)\.html$/, "");
  if (!u.pathname.endsWith("/")) u.pathname += "/";
  return u.href;
}

const safeName = (id) => id.replace(/[^A-Za-z0-9._-]/g, "_");

class Preview {
  constructor({ page, base, timeoutMs, log }) {
    this.page = page;
    this.base = base;
    this.timeoutMs = timeoutMs;
    this.log = log;
    this.current = null;
  }

  url(id) {
    return `${this.base}iframe.html?id=${encodeURIComponent(id)}&viewMode=story`;
  }

  async load(id) {
    this.current = null;
    try {
      await this.page.goto(this.url(id), { waitUntil: "load", timeout: this.timeoutMs * 2 });
    } catch (err) {
      return { ok: false, event: "navigation", message: String(err.message || err).split("\n")[0] };
    }
    const r = await this.page.evaluate(([i, t]) => window.__eldur.waitInitial(i, t), [id, this.timeoutMs]);
    if (r.ok) this.current = id;
    return r;
  }

  /** Shows a story; a story that does not render gets a fresh page. */
  async visit(id) {
    if (this.current === id) {
      const r = await this.call("reset", null);
      if (r.ok) return r;
    }
    if (this.current !== null) {
      const r = await this.call("select", id);
      if (r.ok) {
        this.current = id;
        return r;
      }
      // A timeout or a navigation (Storybook reloads a page whose render
      // it cannot tear down) gets a fresh page; an error is the story's.
      if (r.event !== "timeout" && r.event !== "evaluate") {
        this.current = null;
        return r;
      }
    }
    return this.load(id);
  }

  async call(fn, arg) {
    try {
      return await this.page.evaluate(([f, a, t]) => window.__eldur[f](a, t), [fn, arg, this.timeoutMs]);
    } catch (err) {
      return { ok: false, event: "evaluate", message: String(err.message || err).split("\n")[0] };
    }
  }

  async update(args) {
    const r = await this.call("update", args);
    if (!r.ok && (r.event === "timeout" || r.event === "evaluate")) this.current = null;
    return r;
  }

  async reset(names) {
    const r = await this.call("reset", names || null);
    if (!r.ok) this.current = null;
    return r;
  }

  settle() {
    return this.page.evaluate(() => window.__eldur.settle());
  }
  meta() {
    return this.page.evaluate(() => window.__eldur.meta());
  }
  async snapshot() {
    const snap = await this.page.evaluate(() => window.__eldur.snapshot());
    this.lostRules = Math.max(this.lostRules || 0, snap.lostRules || 0);
    return snap;
  }
  signature() {
    return this.page.evaluate(() => window.__eldur.contentSignature());
  }
  screenshot() {
    return this.page.screenshot({ fullPage: true, animations: "disabled", caret: "hide" });
  }
}

/** Crops a PNG to a CSS-pixel box (rounded outward) in a helper page. */
async function cropPng(cropPage, png, rect) {
  const data = `data:image/png;base64,${png.toString("base64")}`;
  const url = await cropPage.evaluate(
    async ([src, r]) => {
      const img = new Image();
      img.src = src;
      await img.decode();
      const x0 = Math.max(0, Math.floor(r.x));
      const y0 = Math.max(0, Math.floor(r.y));
      const x1 = Math.min(img.naturalWidth, Math.ceil(r.x + r.width));
      const y1 = Math.min(img.naturalHeight, Math.ceil(r.y + r.height));
      const w = Math.max(1, x1 - x0);
      const h = Math.max(1, y1 - y0);
      const c = document.createElement("canvas");
      c.width = w;
      c.height = h;
      c.getContext("2d").drawImage(img, x0, y0, w, h, 0, 0, w, h);
      return c.toDataURL("image/png");
    },
    [data, rect],
  );
  return Buffer.from(url.slice(url.indexOf(",") + 1), "base64");
}

/**
 * Runs a capture. Returns the capture.json object (also written to
 * `out`). `browser` may be passed to reuse one Chromium (tests).
 */
export async function capture(options) {
  const {
    source,
    out,
    components = [],
    stories = [],
    maxSamples = 64,
    viewport = { width: 1280, height: 800 },
    timeoutMs = 15000,
    sharedSheets = true,
    pairs = [],
    maxAssetBytes = MAX_ASSET_BYTES,
    log = () => {},
  } = options;
  const started = Date.now();
  let server = null;
  let base;
  if (!/^https?:\/\//i.test(source)) {
    if (!existsSync(source) || !statSync(source).isDirectory()) {
      throw new Error(`${source} is neither an http(s) URL nor a directory`);
    }
    server = await serveStatic(source);
    base = server.url;
  } else {
    base = storybookBase(source);
  }

  let browser = options.browser;
  const ownBrowser = !browser;
  if (ownBrowser) {
    const { chromium } = await loadPlaywright();
    browser = await chromium.launch();
  }
  const context = await browser.newContext({ viewport, deviceScaleFactor: 1 });
  const failures = [];
  const fail = (f) => {
    failures.push(f);
    log(`  ! ${f.stage}${f.story ? ` ${f.story}` : ""}${f.arg ? ` ${f.arg}` : ""}: ${f.message || f.event}`);
  };
  try {
    await context.addInitScript({ content: INPAGE_SOURCE });
    const getJson = async (rel) => {
      const res = await context.request.get(new URL(rel, base).href, { timeout: 30000, failOnStatusCode: false });
      if (!res.ok()) return null;
      try {
        return JSON.parse((await res.body()).toString("utf8"));
      } catch {
        return null;
      }
    };
    const index = (await getJson("index.json")) || (await getJson("stories.json"));
    if (!index) throw new Error(`no index.json or stories.json under ${base}`);
    const project = (await getJson("project.json")) || {};
    const entries = selectEntries(storyEntries(index), { components, stories });
    if (entries.length === 0) throw new Error("no story matches --components/--stories");
    log(`${entries.length} stories to visit`);

    await rm(out, { recursive: true, force: true });
    await mkdir(path.join(out, "stories"), { recursive: true });
    // Assets are fetched as the page would: with its cookies and the
    // browser's user agent (a font service answers by user agent).
    const probe = await context.newPage();
    const userAgent = await probe.evaluate(() => navigator.userAgent);
    await probe.close();
    const assets = new AssetStore({
      request: context.request,
      assetsDir: path.join(out, "assets"),
      onFailure: fail,
      cookies: (url) => context.cookies(url),
      userAgent,
      maxAssetBytes,
    });
    const finish = async (html, node, prefix) => {
      const resolved = await assets.resolve(markRoot(html, node), prefix);
      return sharedSheets ? assets.shareSheets(resolved, prefix) : resolved;
    };

    const page = await context.newPage();
    const cropPage = await context.newPage();
    const preview = new Preview({ page, base, timeoutMs, log });

    // Pass 1: what each story is.
    const visited = [];
    for (const entry of entries) {
      const r = await preview.visit(entry.id);
      if (!r.ok) {
        fail({ stage: "render", story: entry.id, event: r.event, message: r.message });
        continue;
      }
      const meta = await preview.meta();
      if (!meta) {
        fail({ stage: "render", story: entry.id, event: "meta", message: "no current story in the preview" });
        continue;
      }
      visited.push({ entry, meta, playError: r.event === "playFunctionThrewException" ? r.message : null });
    }

    let groups = groupStories(visited);
    if (components.length) groups = groups.filter((g) => g.stories.some((v) => v.entry.exact));
    const capture = {
      version: FORMAT_VERSION,
      storybook: {
        version: project.storybookVersion || null,
        renderer: String(project.renderer || "").replace(/^@storybook\//, "") || null,
        framework: (project.framework && (project.framework.name || project.framework)) || null,
      },
      viewport,
      components: [],
      source,
      options: { components, stories, maxSamplesPerComponent: maxSamples, sharedSheets, pairs: pairs.map((p) => ({ component: p.component, args: p.args })) },
      failures,
    };
    const usedNames = new Set();

    for (const g of groups) {
      let name = g.name;
      for (let k = 2; usedNames.has(name); k += 1) name = `${g.name}${k}`;
      usedNames.add(name);
      log(`${name}: ${g.stories.length} stories (${g.titles.join(", ")})`);

      // Pass 2: each story's base rendering and whether its args drive it.
      const renderings = [];
      for (const v of g.stories) {
        const r = await preview.visit(v.entry.id);
        if (!r.ok) {
          fail({ stage: "render", story: v.entry.id, event: r.event, message: r.message });
          continue;
        }
        await preview.settle();
        const snap = await preview.snapshot();
        const png = await preview.screenshot();
        const signature = await preview.signature();
        const plan = argPlan(v.meta);
        let kind = "render";
        for (const p of plan.filter((x) => EXPLORED.has(x.kind) && x.values.length).slice(0, 3)) {
          const u = await preview.update({ [p.name]: p.values[0] });
          if (!u.ok) {
            fail({ stage: "trial", story: v.entry.id, arg: p.name, event: u.event, message: u.message });
            break;
          }
          await preview.settle();
          const changed = (await preview.signature()) !== signature;
          const back = await preview.reset([p.name]);
          if (!back.ok) {
            fail({ stage: "trial", story: v.entry.id, arg: p.name, event: back.event, message: back.message });
            break;
          }
          if (changed) {
            kind = "args";
            break;
          }
        }
        renderings.push({ v, snap, png, signature, plan, kind });
      }
      if (renderings.length === 0) continue;

      const argsR =
        chooseArgsStory(
          renderings
            .filter((x) => x.kind === "args")
            .map((x) => ({ x, name: x.v.entry.name, exportName: x.v.entry.exportName, argCount: x.v.meta.initialArgCount })),
        )?.x || null;

      // Samples: the args story with one arg varied at a time (§2.2).
      const samples = [];
      const unexplored = [];
      let actions = [];
      const plan = argsR ? argsR.plan : argPlan(renderings[0].v.meta);
      if (argsR) {
        const id = argsR.v.entry.id;
        let visit = await preview.visit(id);
        let n = 0;
        for (const p of plan) {
          if (!EXPLORED.has(p.kind)) {
            if (p.kind !== "action") unexplored.push({ arg: p.name, reason: "kind" });
            continue;
          }
          if (!visit.ok) {
            unexplored.push({ arg: p.name, reason: "error" });
            continue;
          }
          if (p.values.length === 0) continue;
          if (samples.length + p.values.length > maxSamples) {
            unexplored.push({ arg: p.name, reason: "cap" });
            continue;
          }
          let broke = false;
          for (const value of p.values) {
            const u = await preview.update({ [p.name]: value });
            if (!u.ok) {
              fail({ stage: "sample", story: id, arg: p.name, value, event: u.event, message: u.message });
              broke = true;
              break;
            }
            await preview.settle();
            const snap = await preview.snapshot();
            const signature = await preview.signature();
            n += 1;
            const baseArgs = { ...argsR.v.meta.args };
            for (const q of plan) if (baseArgs[q.name] === undefined && q.base !== undefined && q.kind !== "action") baseArgs[q.name] = q.base;
            samples.push({ n, snap, args: { ...baseArgs, [p.name]: value }, varied: p.name, value, changed: signature !== argsR.signature, error: u.event === "playFunctionThrewException" ? u.message : undefined });
          }
          if (broke) {
            unexplored.push({ arg: p.name, reason: "error" });
            visit = await preview.visit(id);
          } else {
            const back = await preview.reset([p.name]);
            if (!back.ok) visit = await preview.visit(id);
          }
        }

        // Pairs (§3): every combination of two args' values, for an
        // interaction the one-at-a-time samples cannot show.
        for (const pair of pairs.filter((q) => q.component === name)) {
          const [pa, pb] = pair.args.map((a) => plan.find((p) => p.name === a));
          if (!pa || !pb || !EXPLORED.has(pa.kind) || !EXPLORED.has(pb.kind) || !pa.values.length || !pb.values.length) {
            unexplored.push({ pair: pair.args, reason: "kind" });
            continue;
          }
          // Each arg's base value is one of its combinations too.
          const valuesOf = (p) => (p.base === undefined || p.values.some((v) => Object.is(v, p.base)) ? p.values : [p.base, ...p.values]);
          const combos = valuesOf(pa).flatMap((va) => valuesOf(pb).map((vb) => [va, vb]));
          if (combos.length > maxSamples) {
            unexplored.push({ pair: pair.args, reason: "cap" });
            continue;
          }
          visit = await preview.visit(id);
          if (!visit.ok) {
            unexplored.push({ pair: pair.args, reason: "error" });
            continue;
          }
          let broke = false;
          for (const [va, vb] of combos) {
            const u = await preview.update({ [pa.name]: va, [pb.name]: vb });
            if (!u.ok) {
              fail({ stage: "pair", story: id, arg: `${pa.name},${pb.name}`, value: [va, vb], event: u.event, message: u.message });
              broke = true;
              break;
            }
            await preview.settle();
            const snap = await preview.snapshot();
            const signature = await preview.signature();
            n += 1;
            const baseArgs = { ...argsR.v.meta.args };
            for (const q of plan) if (baseArgs[q.name] === undefined && q.base !== undefined && q.kind !== "action") baseArgs[q.name] = q.base;
            samples.push({ n, snap, args: { ...baseArgs, [pa.name]: va, [pb.name]: vb }, pair: [pa.name, pb.name], values: [va, vb], changed: signature !== argsR.signature, error: u.event === "playFunctionThrewException" ? u.message : undefined });
          }
          if (broke) unexplored.push({ pair: pair.args, reason: "error" });
          const back = await preview.reset([pa.name, pb.name]);
          if (!back.ok) preview.current = null;
        }

        // Actions (§0.5): recorders in place of the callback args.
        const names = plan.filter((p) => p.kind === "action").map((p) => p.name);
        if (names.length) {
          visit = await preview.visit(id);
          if (visit.ok) {
            let r;
            try {
              r = await page.evaluate(([a, t]) => window.__eldur.probeActions(a, { timeoutMs: t }), [names, timeoutMs]);
            } catch (err) {
              r = { error: { event: "evaluate", message: String(err.message || err).split("\n")[0] } };
            }
            if (r.error) {
              fail({ stage: "actions", story: id, event: r.error.event, message: r.error.message });
            } else {
              actions = r.actions.map((a) => {
                const params = r.params[a.arg];
                return params ? { ...a, params } : a;
              });
              log(`  actions: ${actions.length} from ${r.probed} of ${r.of} elements`);
            }
            const back = await preview.reset(null);
            if (!back.ok) preview.current = null;
          }
        }
      } else {
        for (const p of plan) if (p.kind !== "action") unexplored.push({ arg: p.name, reason: "no-args-story" });
      }

      // Roots: one structural level for the component, from its args
      // story's renderings (or all its stories when it has none).
      const refSnaps = argsR ? [argsR.snap, ...samples.map((s) => s.snap)] : renderings.map((x) => x.snap);
      const level = structuralLevel(refSnaps.map((s) => s.spine));
      const ref = refSnaps[0].spine;

      const comp = {
        name,
        titles: g.titles,
        argsStory: argsR ? argsR.v.entry.id : null,
        argTypes: argTypesJson(plan),
        stories: [],
        samples: [],
        actions,
        unexplored,
      };
      for (const x of renderings) {
        const id = x.v.entry.id;
        const root = rootOf(x.snap, level, ref);
        const html = await finish(x.snap.html, root.node, "../");
        const file = `stories/${safeName(id)}.html`;
        await writeFile(path.join(out, file), html);
        const layout = x.v.meta.layout || "padded";
        let rect = { x: 0, y: 0, width: viewport.width, height: viewport.height };
        if (layout !== "fullscreen") {
          const r = x.snap.rects[root.node];
          const c = x.snap.rects[x.snap.containerNode];
          if (r && r.width > 0 && r.height > 0) rect = r;
          else if (c && c.width > 0 && c.height > 0) rect = c;
        }
        const pngFile = `stories/${safeName(id)}.png`;
        await writeFile(path.join(out, pngFile), await cropPng(cropPage, x.png, rect));
        const story = {
          id,
          name: x.v.entry.name,
          kind: x.kind,
          args: x.v.meta.args,
          layout,
          html: file,
          png: pngFile,
          title: x.v.entry.title,
          root: root.node,
          rootVia: root.via,
          play: x.v.meta.play,
        };
        if (x.v.playError) story.error = x.v.playError;
        comp.stories.push(story);
      }
      if (argsR) {
        const dir = `samples/${safeName(argsR.v.entry.id)}`;
        if (samples.length) await mkdir(path.join(out, dir), { recursive: true });
        for (const s of samples) {
          const root = rootOf(s.snap, level, ref);
          const file = `${dir}/${s.n}.html`;
          await writeFile(path.join(out, file), await finish(s.snap.html, root.node, "../../"));
          const sample = s.pair
            ? { html: file, args: s.args, pair: s.pair, values: s.values, changed: s.changed, root: root.node, rootVia: root.via }
            : { html: file, args: s.args, varied: s.varied, value: s.value, changed: s.changed, root: root.node, rootVia: root.via };
          if (s.error) sample.error = s.error;
          comp.samples.push(sample);
        }
      }
      log(`  ${comp.stories.length} stories, ${comp.samples.length} samples, args story ${comp.argsStory ?? "none"}, root via ${[...new Set(comp.stories.map((s) => s.rootVia))].join("/")}`);
      capture.components.push(comp);
    }

    capture.stats = {
      seconds: Math.round((Date.now() - started) / 100) / 10,
      assetBytes: assets.bytes,
      lostCssRules: preview.lostRules || 0,
    };
    await writeFile(path.join(out, "capture.json"), `${JSON.stringify(capture, null, 2)}\n`);
    return capture;
  } finally {
    await context.close().catch(() => {});
    if (ownBrowser) await browser.close().catch(() => {});
    if (server) await server.close();
  }
}

/**
 * The pairs of --pairs: an array (or `{ requests: [...] }`) of
 * `{ component, args: [a, b] }`; other keys (capture-requests.json's
 * `properties`) are ignored.
 */
export function parsePairs(json) {
  const list = Array.isArray(json) ? json : json && Array.isArray(json.requests) ? json.requests : null;
  if (!list) throw new Error("expected an array of {component, args: [a, b]}");
  return list.map((p, i) => {
    if (!p || typeof p.component !== "string" || !Array.isArray(p.args) || p.args.length !== 2 || !p.args.every((a) => typeof a === "string")) {
      throw new Error(`entry ${i} is not {component, args: [a, b]}`);
    }
    return { component: p.component, args: [p.args[0], p.args[1]] };
  });
}

async function main(argv) {
  let parsed;
  try {
    parsed = parseArgs({
      args: argv,
      allowPositionals: true,
      options: {
        out: { type: "string", short: "o" },
        components: { type: "string" },
        stories: { type: "string" },
        "max-samples-per-component": { type: "string", default: "64" },
        viewport: { type: "string", default: "1280x800" },
        "timeout-ms": { type: "string", default: "15000" },
        quiet: { type: "boolean", short: "q", default: false },
        // Kept so a command written for the old opt-in still runs.
        "shared-sheets": { type: "boolean", default: false },
        "no-shared-sheets": { type: "boolean", default: false },
        pairs: { type: "string" },
        "max-asset-mb": { type: "string", default: "64" },
        help: { type: "boolean", short: "h", default: false },
      },
    });
  } catch (err) {
    console.error(`${err.message}\n\n${USAGE}`);
    return 2;
  }
  const { values, positionals } = parsed;
  if (values.help) {
    console.log(USAGE);
    return 0;
  }
  if (positionals.length !== 1 || !values.out) {
    console.error(USAGE);
    return 2;
  }
  const list = (s) => (s ? s.split(",").map((x) => x.trim()).filter(Boolean) : []);
  const maxSamples = Number(values["max-samples-per-component"]);
  const timeoutMs = Number(values["timeout-ms"]);
  const maxAssetMb = Number(values["max-asset-mb"]);
  if (!(maxAssetMb > 0)) {
    console.error("--max-asset-mb takes a positive number");
    return 2;
  }
  if (!Number.isInteger(maxSamples) || maxSamples < 0) {
    console.error("--max-samples-per-component takes a whole number");
    return 2;
  }
  let pairs = [];
  if (values.pairs) {
    const text = /^\s*[[{]/.test(values.pairs) ? values.pairs : readFileSync(values.pairs, "utf8");
    try {
      pairs = parsePairs(JSON.parse(text));
    } catch (err) {
      console.error(`--pairs: ${err.message}`);
      return 2;
    }
  }
  const result = await capture({
    source: positionals[0],
    out: values.out,
    components: list(values.components),
    stories: list(values.stories),
    maxSamples,
    viewport: parseViewport(values.viewport),
    timeoutMs: Number.isFinite(timeoutMs) && timeoutMs > 0 ? timeoutMs : 15000,
    sharedSheets: !values["no-shared-sheets"],
    pairs,
    maxAssetBytes: Math.round(maxAssetMb * 1024 * 1024),
    log: values.quiet ? () => {} : (m) => console.error(m),
  });
  const n = result.components.reduce((a, c) => a + c.stories.length + c.samples.length, 0);
  console.error(
    `wrote ${values.out}: ${result.components.length} components, ${n} renderings, ${result.failures.length} failures, ${result.stats.seconds} s`,
  );
  return 0;
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  main(process.argv.slice(2)).then(
    (code) => process.exit(code),
    (err) => {
      console.error(`capture: ${err.message || err}`);
      process.exit(1);
    },
  );
}
