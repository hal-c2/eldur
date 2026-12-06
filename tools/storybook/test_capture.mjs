// Tests of the Storybook capture (node --test). No network: pages are set
// with page.setContent or served from fixtures/ on a loopback port.
//
//   node --test tools/storybook/test_capture.mjs     (or mise run storybook:test)

import assert from "node:assert/strict";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { rm } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { after, before, describe, test } from "node:test";
import { fileURLToPath } from "node:url";

import { loadPlaywright } from "../visual/playwright.mjs";
import { AssetStore } from "./assets.mjs";
import {
  INPAGE_SOURCE,
  argPlan,
  capture,
  chooseArgsStory,
  groupStories,
  markRoot,
  parsePairs,
  parseSummary,
  selectEntries,
  storyEntries,
  structuralLevel,
  structuralRoot,
} from "./capture.mjs";
import { serveStatic } from "./serve.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const FIXTURE = path.join(HERE, "fixtures", "preview");

// The browser tests skip, saying why, without Playwright's Chromium (CI's
// tasks job has none); ELDUR_REQUIRE_PLAYWRIGHT=1 makes that a failure.
let browser;
let noBrowser = false;
try {
  const { chromium } = await loadPlaywright();
  browser = await chromium.launch();
} catch (err) {
  noBrowser = `Playwright's Chromium is not available: ${String(err.message || err).split("\n")[0]}`;
  if (process.env.ELDUR_REQUIRE_PLAYWRIGHT === "1") throw new Error(`ELDUR_REQUIRE_PLAYWRIGHT=1: ${noBrowser}`);
}

const tmpRoot = mkdtempSync(path.join(process.env.TMPDIR || os.tmpdir(), "eldur-storybook-test-"));
let context;
let server;
let otherServer;

before(async () => {
  if (noBrowser) return;
  context = await browser.newContext({ viewport: { width: 800, height: 600 } });
  server = await serveStatic(FIXTURE);
  // Another port is another origin, whose sheets the page cannot read.
  otherServer = await serveStatic(FIXTURE);
});

after(async () => {
  await context?.close();
  await browser?.close();
  await server?.close();
  await otherServer?.close();
  await rm(tmpRoot, { recursive: true, force: true });
});

/**
 * A page with `html`, the capture's in-page code loaded after it. With
 * `at`, the page is served at that URL, so its sheets have an origin.
 */
async function pageWith(html, at = null) {
  const page = await context.newPage();
  if (at) {
    await page.route(at, (route) => route.fulfill({ body: html, contentType: "text/html" }));
    await page.goto(at, { waitUntil: "load" });
  } else {
    await page.setContent(html, { waitUntil: "load" });
  }
  await page.addScriptTag({ content: INPAGE_SOURCE });
  return page;
}

const nodesInOrder = (html) => [...html.matchAll(/data-eldur-node="n(\d+)"/g)].map((m) => Number(m[1]));
const between = (html, a, b) => html.slice(html.indexOf(a), html.indexOf(b, html.indexOf(a)));

// ------------------------------------------------------------ pure parts

describe("arg plan (§2.2)", () => {
  const meta = (argTypes, args = {}, functionArgs = []) => ({ argTypes, args, functionArgs });

  test("kinds and the values each kind explores", () => {
    const plan = argPlan(
      meta(
        {
          primary: { type: { name: "boolean" }, control: { type: "boolean" } },
          variant: { type: { name: "string" }, control: { type: "radio" }, options: ["a", "b", "c"] },
          label: { type: { name: "string" }, control: { type: "text" } },
          count: { control: { type: "number", min: 0, max: 4 } },
          icon: { type: { name: "object" }, options: ["Add", "None"], mapping: true },
          style: { type: { name: "object" }, control: { type: "object" } },
          color: { control: { type: "color" } },
          when: { control: { type: "date" } },
          children: { type: { name: "other", value: "ReactNode" } },
          onClick: { type: { name: "function" } },
          onHover: { action: "hovered" },
        },
        { primary: true, variant: "b", count: 3 },
        ["onChange"],
      ),
    );
    const by = Object.fromEntries(plan.map((p) => [p.name, p]));
    assert.equal(by.primary.kind, "boolean");
    assert.deepEqual(by.primary.values, [false]);
    assert.equal(by.variant.kind, "enum");
    assert.deepEqual(by.variant.values, ["a", "c"]);
    assert.deepEqual(by.label.values, ["Eldur·probe·label"]);
    // base 3: 4 and 9, both clamped to max 4, then the base's own value dropped.
    assert.equal(by.count.kind, "number");
    assert.deepEqual(by.count.values, [4]);
    assert.equal(by.icon.kind, "enum");
    assert.deepEqual(by.icon.values, ["Add", "None"]);
    assert.equal(by.style.kind, "object");
    assert.equal(by.color.kind, "color");
    assert.equal(by.when.kind, "date");
    assert.equal(by.children.kind, "node");
    assert.equal(by.onClick.kind, "action");
    assert.equal(by.onHover.kind, "action");
    assert.equal(by.onChange.kind, "action", "a function arg without an argType is an action");
    for (const k of ["style", "color", "when", "children", "onClick"]) assert.deepEqual(by[k].values, []);
  });

  test("unset args take their default for the base", () => {
    const plan = argPlan(
      meta({
        kind: { type: { name: "union" }, options: ["primary", "ghost"], tableDefault: '"primary"' },
        size: { options: ["sm", "lg"], tableDefault: "Size.md" },
        disabled: { type: { name: "boolean" }, tableDefault: "false" },
        n: { type: { name: "number" }, defaultValue: 2 },
      }),
    );
    const by = Object.fromEntries(plan.map((p) => [p.name, p]));
    assert.equal(by.kind.base, "primary");
    assert.deepEqual(by.kind.values, ["ghost"]);
    assert.equal(by.size.base, undefined, "a default that is no option is no base");
    assert.deepEqual(by.size.values, ["sm", "lg"]);
    assert.equal(by.disabled.base, false);
    assert.deepEqual(by.disabled.values, [true]);
    assert.deepEqual(by.n.values, [3, 7]);
  });

  test("docs table defaults", () => {
    assert.equal(parseSummary('"primary"'), "primary");
    assert.equal(parseSummary("'lg'"), "lg");
    assert.equal(parseSummary("false"), false);
    assert.equal(parseSummary("12"), 12);
    assert.equal(parseSummary("() => {}"), undefined);
    assert.equal(parseSummary(undefined), undefined);
  });
});

describe("index and grouping", () => {
  const index = JSON.parse(readFileSync(path.join(FIXTURE, "index.json"), "utf8"));

  test("docs entries are not stories", () => {
    const ids = storyEntries(index).map((e) => e.id);
    assert.ok(!ids.includes("components-button--docs"));
    assert.ok(ids.includes("components-button--playground"));
  });

  test("--components takes a title, its last segment, or that in PascalCase, case aside", () => {
    const entries = storyEntries(index);
    for (const name of ["Components/Button", "Button", "button", "components/button"]) {
      const sel = selectEntries(entries, { components: [name] });
      const exact = sel.filter((e) => e.exact).map((e) => e.title);
      assert.deepEqual([...new Set(exact)], ["Components/Button"], name);
      // Titles below come along, to be kept only if they are the same component.
      assert.ok(sel.some((e) => e.title === "Components/Button/Set" && !e.exact));
    }
    const card = selectEntries(entries, { components: ["Card"] });
    assert.deepEqual([...new Set(card.map((e) => e.title))], ["Widgets/Card", "Widgets/Card/Features"]);
    const one = selectEntries(entries, { stories: ["widgets-card--default"] });
    assert.deepEqual(one.map((e) => e.id), ["widgets-card--default"]);
  });

  test("components by identity, title when unset, sub-titles merged", () => {
    const v = (id, title, componentKey, extra = {}) => ({
      entry: { id, title },
      meta: { componentKey, componentFingerprint: componentKey && `fp-${componentKey}`, componentName: extra.name || null, epoch: extra.epoch || "e1" },
    });
    const groups = groupStories([
      v("b--1", "Components/Button", "e1:1", { name: "Button" }),
      v("bf--1", "Components/Button/Features", "e1:1", { name: "Button" }),
      v("bs--1", "Components/Button/Set", "e1:2", { name: "ButtonSet" }),
      v("c--1", "Widgets/Text Field", null),
      v("cf--1", "Widgets/Text Field/Features", null),
      // After a reload: a new key, the same fingerprint.
      v("b--2", "Components/Button", "e2:7", { name: "Button", epoch: "e2" }),
    ]);
    // The reload's key fingerprint is "fp-e2:7", unlike "fp-e1:1"; it is a new group.
    const names = groups.map((g) => g.name);
    assert.deepEqual(names.slice(0, 3), ["Button", "ButtonSet", "TextField"]);
    assert.deepEqual(groups[0].titles, ["Components/Button", "Components/Button/Features"]);
    assert.deepEqual(groups[2].titles, ["Widgets/Text Field", "Widgets/Text Field/Features"]);
    assert.deepEqual(groups[2].stories.map((s) => s.entry.id), ["c--1", "cf--1"]);
  });

  test("a component seen again after a reload is found by its fingerprint", () => {
    const groups = groupStories([
      { entry: { id: "a", title: "A" }, meta: { componentKey: "e1:1", componentFingerprint: "Button|ab", componentName: "Button", epoch: "e1" } },
      { entry: { id: "b", title: "A" }, meta: { componentKey: "e2:1", componentFingerprint: "Button|ab", componentName: "Button", epoch: "e2" } },
    ]);
    assert.equal(groups.length, 1);
    assert.equal(groups[0].stories.length, 2);
  });
});

describe("the args story", () => {
  const c = (name, argCount, exportName = undefined) => ({ name, exportName, argCount });

  test("a conventional name wins over more args: Playground, Default, then Primary or Basic", () => {
    // Carbon's Button: IconButtonWithBadge has more args than Default.
    assert.equal(chooseArgsStory([c("Icon Button With Badge", 9), c("Default", 6)]).name, "Default");
    assert.equal(chooseArgsStory([c("Primary", 9), c("Default", 2), c("Playground", 1)]).name, "Playground");
    assert.equal(chooseArgsStory([c("Large", 9), c("Basic", 2)]).name, "Basic");
    assert.equal(chooseArgsStory([c("Large", 9), c("Primary", 2)]).name, "Primary");
    // Case and separators do not matter, and the export name counts.
    assert.equal(chooseArgsStory([c("Wide", 9), c("Overview", 2, "PLAYGROUND")]).name, "Overview");
    assert.equal(chooseArgsStory([c("Wide", 9), c("play_ground", 1)]).name, "play_ground");
  });

  test("without one, the most args, then the first", () => {
    assert.equal(chooseArgsStory([c("A", 2), c("B", 5), c("C", 5)]).name, "B");
    assert.equal(chooseArgsStory([c("Default", 2), c("Default", 3)]).argCount, 3);
    assert.equal(chooseArgsStory([]), null);
  });
});

describe("--pairs", () => {
  test("takes capture-requests.json's entries and ignores their other keys", () => {
    assert.deepEqual(parsePairs([{ component: "Button", args: ["primary", "size"], properties: ["x"] }]), [
      { component: "Button", args: ["primary", "size"] },
    ]);
    assert.deepEqual(parsePairs({ requests: [{ component: "B", args: ["a", "b"] }] }), [{ component: "B", args: ["a", "b"] }]);
  });

  test("rejects what is not a pair", () => {
    assert.throws(() => parsePairs({}), /expected an array/);
    assert.throws(() => parsePairs([{ component: "B", args: ["a"] }]), /entry 0/);
    assert.throws(() => parsePairs([{ args: ["a", "b"] }]), /entry 0/);
  });
});

describe("structural root (§2.1)", () => {
  const el = (node, sig, wrapper = true, single = true) => ({ node, sig, wrapper, single });

  test("down through the same single-child wrappers, stopping where renderings differ", () => {
    const a = [el("n4", "div theme"), el("n5", "div wrap"), el("n6", 'button class="btn"', false, true), el("n7", "span")];
    const b = [el("n4", "div theme"), el("n5", "div wrap"), el("n6", 'button class="btn primary"', false, true), el("n7", "span")];
    const level = structuralLevel([a, b]);
    assert.equal(level, 2);
    assert.equal(structuralRoot(a, level, a), "n6");
    assert.equal(structuralRoot(b, level, a), "n6");
  });

  test("a wrapper that differs, or has several children, is the root", () => {
    const a = [el("n4", "div theme"), el("n5", 'div data-loading="false"')];
    const b = [el("n4", "div theme"), el("n5", 'div data-loading="true"')];
    assert.equal(structuralLevel([a, b]), 1);
    const c = [el("n4", "div theme"), el("n5", "div row", true, false)];
    assert.equal(structuralLevel([c]), 1);
    assert.equal(structuralRoot(c, 1, c), "n5");
  });

  test("a story unlike the reference stops where it departs from it", () => {
    const ref = [el("n4", "div theme"), el("n5", "div wrap"), el("n6", "button", false)];
    const gallery = [el("n4", "div theme"), el("n5", "div wrap"), el("n6", "div row", true, false)];
    assert.equal(structuralRoot(gallery, 2, ref), "n6");
    assert.equal(structuralRoot([], 2, ref), null);
  });

  test("markRoot marks one element and does not confuse n1 with n12", () => {
    const html = '<a data-eldur-node="n12"></a><b data-eldur-node="n1"></b>';
    assert.equal(markRoot(html, "n1"), '<a data-eldur-node="n12"></a><b data-eldur-node="n1" data-eldur-root></b>');
  });
});

// ------------------------------------------------------------ the serializer

describe("snapshot serialization", { skip: noBrowser }, () => {
  test("sheets are rebuilt from cssRules, insertRule'd and adopted ones included", async () => {
    const page = await pageWith(`<!doctype html><html><head>
      <style>.a { color: red; }</style><style id="cssinjs"></style></head>
      <body><div id="storybook-root"><p class="a b c">x</p></div></body></html>`);
    await page.evaluate(() => {
      const sheet = document.getElementById("cssinjs").sheet;
      sheet.insertRule(".b { color: green; }");
      sheet.insertRule("@media (min-width: 1px) { .c { margin: 1px; } }", 1);
      document.styleSheets[0].insertRule(".a2 { color: blue; }", 1);
      const adopted = new CSSStyleSheet();
      adopted.replaceSync(".adopted { padding: 2px; }");
      document.adoptedStyleSheets = [adopted];
    });
    const snap = await page.evaluate(() => window.__eldur.snapshot({ component: null, args: {} }));
    const head = between(snap.html, "<head", "</head>");
    assert.match(head, /<style>\.a \{ color: red; \}\n\.a2 \{ color: blue; \}<\/style>/);
    assert.match(head, /\.b \{ color: green; \}/);
    assert.match(head, /@media \(min-width: 1px\) \{\s*\.c \{ margin: 1px; \}\s*\}/);
    assert.match(head, /<style>\.adopted \{ padding: 2px; \}<\/style>/);
    assert.ok(!snap.html.includes("data-eldur-capture"), "the capture's own motion sheet is left out");
    await page.close();
  });

  test("a var() shorthand Chromium cannot serialize comes back from its source", async () => {
    const page = await pageWith(`<!doctype html><html><head>
      <style>.a { background: linear-gradient(var(--c), blue); background-attachment: fixed; }
      @media (min-width: 1px) { .b, .x > .y { margin: var(--m) 2px; margin-left: 3px; } }</style><style id="js"></style>
      </head><body><div id="storybook-root"><p>x</p></div></body></html>`);
    await page.evaluate(() => document.getElementById("js").sheet.insertRule(".d { padding: var(--p) 1px; padding-top: 0 }"));
    const snap = await page.evaluate(() => window.__eldur.snapshot({ component: null, args: {} }));
    const head = between(snap.html, "<head", "</head>");
    assert.ok(!/:\s*;/.test(head), `blanked declarations left: ${head}`);
    assert.match(head, /\.a \{ background: linear-gradient\(var\(--c\), blue\); background-attachment: fixed; \}/);
    assert.match(head, /\.b, \.x > \.y \{ margin: var\(--m\) 2px; margin-left: 3px; \}/);
    assert.match(head, /\.d \{ padding: var\(--p\) 1px; padding-top: 0; \}/);
    assert.equal(snap.lostRules, 0);
    await page.close();
  });

  test("an empty custom property is a value, not a blanked one", async () => {
    // The "space toggle" idiom (lightningcss, Primer): `--x: ;` is valid CSS.
    const page = await pageWith(`<!doctype html><html><head>
      <style>[data-mode="dark"] input { --on: ; --off: initial; color-scheme: dark; }</style>
      </head><body><div id="storybook-root"><p>x</p></div></body></html>`);
    const snap = await page.evaluate(() => window.__eldur.snapshot({ component: null, args: {} }));
    assert.match(snap.html, /\[data-mode="dark"\] input \{ --on: ; --off: initial; color-scheme: dark; \}/);
    assert.equal(snap.lostRules, 0);
    await page.close();
  });

  test("form state is written back as attributes", async () => {
    const page = await pageWith(`<!doctype html><html><head></head><body><div id="storybook-root"><form>
      <input id="t" value="authored"><input id="c" type="checkbox" checked><input id="i" type="checkbox">
      <input id="r" type="radio" name="r"><select id="s"><option selected>a</option><option>b</option></select>
      <textarea id="ta">authored</textarea></form></div></body></html>`);
    await page.evaluate(() => {
      document.getElementById("t").value = "typed \"quoted\"";
      document.getElementById("c").checked = false;
      document.getElementById("i").indeterminate = true;
      document.getElementById("r").checked = true;
      document.getElementById("s").selectedIndex = 1;
      document.getElementById("ta").value = "typed <text>";
    });
    const { html } = await page.evaluate(() => window.__eldur.snapshot({ component: null, args: {} }));
    assert.match(html, /<input data-eldur-node="n\d+" id="t" value="typed &quot;quoted&quot;">/);
    assert.match(html, /<input data-eldur-node="n\d+" id="c" type="checkbox">/);
    assert.match(html, /<input data-eldur-node="n\d+" id="i" type="checkbox" indeterminate>/);
    assert.match(html, /<input data-eldur-node="n\d+" id="r" type="radio" name="r" checked>/);
    assert.match(html, /<option data-eldur-node="n\d+">a<\/option><option data-eldur-node="n\d+" selected>b<\/option>/);
    assert.match(html, /<textarea data-eldur-node="n\d+" id="ta">typed &lt;text&gt;<\/textarea>/);
    await page.close();
  });

  test("every element is numbered in tree order; scripts, handlers and Storybook's chrome are left out", async () => {
    const page = await pageWith(`<!doctype html><html lang="en" class="theme"><head><title>t</title></head>
      <body class="sb-main-padded" data-theme="dark"><div class="sb-wrapper">chrome</div>
      <div id="storybook-root"><div class="w"><button onclick="alert(1)">a<b>b</b></button><a href="javascript:void 0">l</a><script>1</script></div></div>
      <div id="storybook-docs"></div><div class="portal"><span>overlay</span></div><script>2</script></body></html>`);
    const { html, containerNode } = await page.evaluate(() => window.__eldur.snapshot({ component: null, args: {} }));
    const ids = nodesInOrder(html);
    assert.deepEqual(ids, ids.map((_, i) => i), "n0, n1, ... in document order");
    assert.match(html, /^<!DOCTYPE html><html data-eldur-node="n0" lang="en" class="theme"><head data-eldur-node="n1">/);
    assert.match(html, /<body data-eldur-node="n2" class="sb-main-padded" data-theme="dark"><div data-eldur-node="n3" id="storybook-root">/);
    assert.equal(containerNode, "n3");
    assert.ok(!/<script|onclick|javascript:|sb-wrapper|storybook-docs/.test(html), html);
    assert.match(html, /<div data-eldur-node="n\d+" class="portal"><span data-eldur-node="n\d+">overlay<\/span><\/div>/);
    await page.close();
  });

  test("shadow roots are written as declarative ones with their sheets", async () => {
    const page = await pageWith(`<!doctype html><html><head></head><body><div id="storybook-root"><x-el></x-el></div></body></html>`);
    await page.evaluate(() => {
      const host = document.querySelector("x-el");
      const root = host.attachShadow({ mode: "open" });
      root.innerHTML = "<style>:host { display: block; }</style><span>inside</span><slot></slot>";
    });
    const { html } = await page.evaluate(() => window.__eldur.snapshot({ component: null, args: {} }));
    assert.match(html, /<x-el data-eldur-node="n4"><template shadowrootmode="open"><style>:host \{ display: block; \}<\/style><span data-eldur-node="n5">inside<\/span><slot data-eldur-node="n6"><\/slot><\/template><\/x-el>/);
    await page.close();
  });

  test("the root: React's fiber of the story's component, else the structural spine", async () => {
    const page = await pageWith(`<!doctype html><html><head></head><body><div id="storybook-root">
      <div class="theme"><div class="wrap"><button class="btn"><span>a</span></button></div></div></div></body></html>`);
    const snap = await page.evaluate(() => {
      // A fiber tree as React 18/19 leaves it on the container: host root,
      // a decorator component, the story's component, its host button.
      const Decorator = function Decorator() {};
      const Button = { $$typeof: Symbol.for("react.forward_ref"), render() {}, displayName: "Button" };
      const el = (s) => document.querySelector(s);
      const host = (sel, child) => ({ tag: 5, type: el(sel).localName, stateNode: el(sel), child });
      const button = host(".btn", null);
      const buttonFiber = { tag: 11, type: Button, elementType: Button, child: button, memoizedProps: { kind: "primary" } };
      const wrap = host(".wrap", buttonFiber);
      const theme = host(".theme", wrap);
      const decorator = { tag: 0, type: Decorator, elementType: Decorator, child: theme, memoizedProps: {} };
      const hostRoot = { tag: 3, child: decorator };
      const container = el("#storybook-root");
      container.__reactContainer$test = { stateNode: { current: hostRoot } };
      window.__Button = Button;
      return window.__eldur.snapshot({ component: Button, args: { kind: "primary" } });
    });
    assert.equal(snap.runtime.react.componentMatch.node, "n6", "the button");
    assert.deepEqual(
      snap.spine.map((s) => [s.node, s.tag, s.wrapper, s.single]),
      [["n4", "div", true, true], ["n5", "div", true, true], ["n6", "button", false, true], ["n7", "span", true, false]],
    );
    assert.equal(structuralRoot(snap.spine, structuralLevel([snap.spine]), snap.spine), "n6");
    await page.close();
  });

  test("url()s and image sources become copied assets; an unreadable sheet is fetched", async () => {
    const page = await pageWith(`<!doctype html><html><head>
      <link rel="stylesheet" href="theme.css">
      <link rel="stylesheet" href="${otherServer.url}theme.css">
      <style>.x { background-image: url(pic.svg), url("data:image/png;base64,AA=="); }</style></head>
      <body><div id="storybook-root"><img src="pic.svg" srcset="pic.svg 2x" loading="lazy"><p style="background: url('pic.svg')">p</p></div></body></html>`, `${server.url}page.html`);
    const { html } = await page.evaluate(() => window.__eldur.snapshot({ component: null, args: {} }));
    assert.ok(html.includes("\u0001"), "tokens before resolving");
    const out = path.join(tmpRoot, "assets-test");
    const failures = [];
    const store = new AssetStore({ request: context.request, assetsDir: path.join(out, "assets"), onFailure: (f) => failures.push(f) });
    const resolved = await store.resolve(html, "../");
    assert.deepEqual(failures, []);
    assert.ok(!resolved.includes("\u0001"), "every token resolved");
    const svg = /\.\.\/assets\/([0-9a-f]{16})\.svg/.exec(resolved);
    assert.ok(svg, resolved);
    assert.ok(existsSync(path.join(out, "assets", `${svg[1]}.svg`)));
    assert.match(resolved, /<img data-eldur-node="n\d+" src="\.\.\/assets\/[0-9a-f]{16}\.svg">/);
    assert.match(resolved, /<p data-eldur-node="n\d+" style="background: url\(&quot;\.\.\/assets\/[0-9a-f]{16}\.svg&quot;\)">/);
    assert.match(resolved, /url\("data:image\/png;base64,AA=="\)/);
    assert.match(resolved, /src: url\("\.\.\/assets\/[0-9a-f]{16}\.woff2"\)/);
    // Same-origin and cross-origin copies of theme.css both arrive as <style>.
    assert.equal(resolved.match(/\.card\.raised/g).length, 2);
    assert.ok(!/<link/.test(resolved));
    // The shared-sheet form links one file per distinct sheet.
    const shared = await store.shareSheets(resolved, "../");
    assert.ok(!/<style>/.test(between(shared, "<head", "</head>")));
    const links = [...shared.matchAll(/<link rel="stylesheet" href="\.\.\/assets\/([0-9a-f]{16}\.css)">/g)].map((m) => m[1]);
    assert.equal(links.length, 3);
    // A second snapshot with the same sheets links the same files.
    const before = store.bytes;
    const again = await store.shareSheets(resolved, "../");
    assert.equal(again, shared);
    assert.equal(store.bytes, before, "nothing written twice");
    const css = readFileSync(path.join(out, "assets", links[0]), "utf8");
    assert.match(css, /url\("[0-9a-f]{16}\.(svg|woff2)"\)/, "a shared sheet's urls are relative to it");
    await page.close();
  });
});

describe("serving and fetching without a browser", () => {
  test("a file the server cannot read is a 500, and the server goes on serving", async (t) => {
    if (process.getuid?.() === 0) return t.skip("root reads every file");
    const dir = path.join(tmpRoot, "unreadable");
    mkdirSync(dir, { recursive: true });
    writeFileSync(path.join(dir, "locked.txt"), "secret");
    chmodSync(path.join(dir, "locked.txt"), 0o000);
    writeFileSync(path.join(dir, "open.txt"), "fine");
    const served = await serveStatic(dir);
    try {
      const locked = await fetch(`${served.url}locked.txt`);
      assert.equal(locked.status, 500);
      await locked.arrayBuffer();
      const open = await fetch(`${served.url}open.txt`);
      assert.equal(open.status, 200);
      assert.equal(await open.text(), "fine");
    } finally {
      await served.close();
    }
  });

  test("an asset over the cap is cut off and left out; cookies and the user agent are sent", async () => {
    let sent = 0;
    let seen = {};
    const big = createServer((req, res) => {
      if (req.url === "/endless") {
        // No Content-Length: only reading the body shows how big it is.
        res.writeHead(200, { "content-type": "image/png" });
        const chunk = Buffer.alloc(64 * 1024);
        const pump = () => {
          while (sent < 64 * 1024 * 1024) {
            sent += chunk.length;
            if (!res.write(chunk)) return res.once("drain", pump);
          }
          res.end();
        };
        res.on("close", () => res.removeAllListeners("drain"));
        pump();
      } else if (req.url === "/declared") {
        res.writeHead(200, { "content-type": "image/png", "content-length": String(1 << 30) });
        res.write("x");
      } else {
        seen = { cookie: req.headers.cookie, agent: req.headers["user-agent"] };
        res.writeHead(200, { "content-type": "image/svg+xml" }).end("<svg/>");
      }
    });
    await new Promise((resolve) => big.listen(0, "127.0.0.1", resolve));
    const base = `http://127.0.0.1:${big.address().port}`;
    const failures = [];
    const store = new AssetStore({
      assetsDir: path.join(tmpRoot, "capped", "assets"),
      onFailure: (f) => failures.push(f),
      maxAssetBytes: 1024 * 1024,
      cookies: async (url) => (url.startsWith(base) ? [{ name: "session", value: "s1" }, { name: "theme", value: "dark" }] : []),
      userAgent: "Mozilla/5.0 Chromium-test",
    });
    try {
      assert.equal(await store.copy(`${base}/endless`), null);
      assert.ok(sent < 16 * 1024 * 1024, `the download was stopped, not read to the end (${sent} bytes sent)`);
      assert.equal(await store.copy(`${base}/declared`), null);
      assert.match(await store.copy(`${base}/small.svg`), /^[0-9a-f]{16}\.svg$/);
      assert.deepEqual(seen, { cookie: "session=s1; theme=dark", agent: "Mozilla/5.0 Chromium-test" });
      assert.deepEqual(
        failures.map((f) => [f.stage, f.url.slice(base.length), f.message]),
        [
          ["asset", "/endless", "larger than 1 MiB, the cap (--max-asset-mb)"],
          ["asset", "/declared", "larger than 1 MiB, the cap (--max-asset-mb)"],
        ],
      );
      assert.ok(store.bytes < 1024, "nothing of the cut-off assets was kept");
    } finally {
      big.closeAllConnections();
      await new Promise((resolve) => big.close(resolve));
    }
  });
});

// ------------------------------------------------------------ end to end

describe("capture of the fake preview", { skip: noBrowser }, () => {
  let result;
  let out;

  before(async () => {
    out = path.join(tmpRoot, "capture");
    result = await capture({ source: FIXTURE, out, browser, timeoutMs: 3000, viewport: { width: 640, height: 480 } });
  });

  const component = (name) => result.components.find((c) => c.name === name);

  test("capture.json: version, Storybook, viewport, components", () => {
    const disk = JSON.parse(readFileSync(path.join(out, "capture.json"), "utf8"));
    assert.deepEqual(disk, JSON.parse(JSON.stringify(result)));
    assert.equal(disk.version, 1);
    assert.deepEqual(disk.storybook, { version: "10.0.0-fixture", renderer: "html", framework: "fixture" });
    assert.deepEqual(disk.viewport, { width: 640, height: 480 });
    assert.deepEqual(disk.components.map((c) => c.name), ["Button", "ButtonSet", "Card"]);
  });

  test("the args story is chosen by trying, not by its number of args", () => {
    const b = component("Button");
    assert.deepEqual(b.titles, ["Components/Button", "Components/Button/Features"]);
    assert.equal(b.argsStory, "components-button--playground");
    const kinds = Object.fromEntries(b.stories.map((s) => [s.id, s.kind]));
    assert.deepEqual(kinds, {
      "components-button--gallery": "render",
      "components-button--playground": "args",
      "components-button--label-only": "args",
      "components-button-features--primary": "render",
    });
  });

  test("args are explored one at a time from the base", () => {
    const b = component("Button");
    assert.deepEqual(
      b.samples.map((s) => [s.varied, s.value]),
      [
        ["label", "Eldur·probe·label"],
        ["primary", true],
        ["size", "small"],
        ["size", "large"],
        ["count", 1],
        ["count", 3],
        ["disabled", true],
      ],
    );
    const large = b.samples.find((s) => s.value === "large");
    assert.deepEqual(large.args, { label: "Hello", primary: false, size: "large", count: 0, disabled: false });
    assert.ok(b.samples.every((s) => s.changed));
    assert.deepEqual(b.unexplored, [{ arg: "style", reason: "kind" }]);
    assert.equal(b.argTypes.size.kind, "enum");
    assert.deepEqual(b.argTypes.size.options, ["small", "medium", "large"]);
    assert.equal(b.argTypes.size.default, "medium");
    assert.deepEqual(b.argTypes.onClick, { kind: "action", type: "function" });
    const html = readFileSync(path.join(out, large.html), "utf8");
    assert.match(html, /<button data-eldur-node="n6" data-eldur-root class="btn btn-large"/);
  });

  test("roots, snapshots and screenshots", () => {
    const b = component("Button");
    for (const s of b.stories) {
      assert.equal(s.rootVia, "structural", s.id);
      assert.equal(s.root, "n6", s.id);
      const html = readFileSync(path.join(out, s.html), "utf8");
      assert.ok(!/<script/i.test(html));
      assert.equal((html.match(/data-eldur-root/g) || []).length, 1);
      assert.match(html, /<div data-eldur-node="n4" class="theme" style="--accent: rebeccapurple">/);
      const png = readFileSync(path.join(out, s.png));
      assert.equal(png.subarray(1, 4).toString(), "PNG");
    }
    // The gallery's root is its row, which has two children.
    const gallery = readFileSync(path.join(out, "stories/components-button--gallery.html"), "utf8");
    assert.match(gallery, /<div data-eldur-node="n6" data-eldur-root class="row">/);
    // A padded story's screenshot is its root's box, not the viewport.
    const png = readFileSync(path.join(out, "stories/components-button--playground.png"));
    const width = png.readUInt32BE(16);
    const height = png.readUInt32BE(20);
    assert.ok(width < 200 && height < 60, `${width}x${height}`);
    const assets = readdirSync(path.join(out, "assets"));
    assert.ok(assets.some((f) => f.endsWith(".svg")) && assets.some((f) => f.endsWith(".woff2")), assets.join());
  });

  test("actions are probed on the story's elements", () => {
    assert.deepEqual(component("Button").actions, [{ arg: "onClick", event: "click", node: "n6", params: ["event"] }]);
    // A handler on an element with no role or tabindex is found too.
    const card = component("Card");
    assert.deepEqual(card.actions, [{ arg: "onHover", event: "mouseover", node: "n8", params: ["event"] }]);
    const html = readFileSync(path.join(out, "stories/widgets-card--default.html"), "utf8");
    assert.match(html, /<div data-eldur-node="n8" class="hover-zone">zone<\/div>/);
  });

  test("a story without a component is grouped by title", () => {
    const card = component("Card");
    assert.deepEqual(card.titles, ["Widgets/Card", "Widgets/Card/Features"]);
    assert.equal(card.argsStory, "widgets-card--default");
    assert.deepEqual(card.samples.map((s) => s.varied), ["heading", "raised"]);
  });

  test("a story that fails is recorded, not fatal", () => {
    assert.deepEqual(result.failures, [
      {
        stage: "render",
        story: "components-button-features--broken",
        event: "storyThrewException",
        message: "this story does not render",
      },
    ]);
    assert.ok(!component("Button").stories.some((s) => s.id.endsWith("broken")));
  });

  test("--components keeps a sub-title only when it is the same component; the cap says what it left", async () => {
    const out2 = path.join(tmpRoot, "capture-cap");
    const r = await capture({ source: FIXTURE, out: out2, browser, timeoutMs: 3000, components: ["Components/Button"], maxSamples: 3 });
    assert.deepEqual(r.components.map((c) => c.name), ["Button"]);
    const b = r.components[0];
    // An arg whose values do not all fit is left whole; a later one that fits is taken.
    assert.deepEqual(b.samples.map((s) => s.varied), ["label", "primary", "disabled"]);
    assert.equal(r.options.sharedSheets, true);
    assert.deepEqual(b.unexplored, [
      { arg: "size", reason: "cap" },
      { arg: "count", reason: "cap" },
      { arg: "style", reason: "kind" },
    ]);
    assert.equal(r.options.maxSamplesPerComponent, 3);
  });

  test("sheets are shared by default; --no-shared-sheets inlines them", async () => {
    const shared = readFileSync(path.join(out, "stories/components-button--playground.html"), "utf8");
    assert.equal(result.options.sharedSheets, true);
    assert.match(shared, /<link rel="stylesheet" href="\.\.\/assets\/[0-9a-f]{16}\.css">/);
    const out3 = path.join(tmpRoot, "capture-inline");
    const r = await capture({ source: FIXTURE, out: out3, browser, timeoutMs: 3000, components: ["Widgets/Card"], sharedSheets: false });
    assert.equal(r.options.sharedSheets, false);
    const inline = readFileSync(path.join(out3, r.components[0].stories[0].html), "utf8");
    assert.ok(/<style>/.test(inline) && !/<link rel="stylesheet"/.test(inline));
  });

  test("--pairs samples every combination of two args' values, base values included", async () => {
    const out4 = path.join(tmpRoot, "capture-pairs");
    const r = await capture({
      source: FIXTURE,
      out: out4,
      browser,
      timeoutMs: 3000,
      components: ["Components/Button"],
      pairs: [
        { component: "Button", args: ["primary", "size"] },
        { component: "Button", args: ["label", "style"] },
        { component: "Other", args: ["a", "b"] },
      ],
    });
    const b = r.components[0];
    const pairs = b.samples.filter((s) => s.pair);
    assert.deepEqual(
      pairs.map((s) => s.values),
      [
        [false, "medium"],
        [false, "small"],
        [false, "large"],
        [true, "medium"],
        [true, "small"],
        [true, "large"],
      ],
    );
    for (const s of pairs) {
      assert.deepEqual(s.pair, ["primary", "size"]);
      assert.equal(s.varied, undefined, "a pair sample is a combination one (§2)");
      assert.equal(s.args.primary, s.values[0]);
      assert.equal(s.args.size, s.values[1]);
      assert.equal(s.args.label, "Hello");
    }
    assert.ok(pairs.find((s) => s.values[0] && s.values[1] === "large").changed);
    const html = readFileSync(path.join(out4, pairs[5].html), "utf8");
    assert.match(html, /<button data-eldur-node="n6" data-eldur-root class="btn btn-large primary"/);
    // The one-at-a-time samples are still all there, before the pairs.
    assert.equal(b.samples.filter((s) => s.varied).length, 7);
    assert.deepEqual(b.unexplored.filter((u) => u.pair), [{ pair: ["label", "style"], reason: "kind" }]);
    assert.deepEqual(r.options.pairs.length, 3);
  });
});
