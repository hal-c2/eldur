#!/usr/bin/env node
/**
 * Chromium's picture of a page given by URL, at the viewport the harness uses.
 *
 * Usage: node tools/acid/shot.mjs <url> <out.png> [--width 1280] [--height 800] [--wait ms]
 *                                  [--exempt rects.json]
 *
 * Unlike tools/visual/render_html.mjs it loads a URL, fragment included (Acid2
 * is taken at `#top`), and waits a stated time after `load`: Acid3 scores
 * itself on timers for a few seconds after the page has loaded.
 *
 * `--exempt` also writes the viewport rectangles of what a test may exempt
 * from pixel comparison: each line of text (a text node's client rects) and
 * each form widget. Acid1 asks to be matched "except font rasterization and
 * form widgets".
 */

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const { loadPlaywright } = await import(
  pathToFileURL(path.join(here, "..", "visual", "playwright.mjs")).href
);

const args = process.argv.slice(2);
const positional = [];
const opts = { width: 1280, height: 800, wait: 1000 };
let exempt = null;
for (let i = 0; i < args.length; i++) {
  const a = args[i];
  if (a === "--exempt") {
    exempt = args[++i];
  } else if (a === "--width" || a === "--height" || a === "--wait") {
    opts[a.slice(2)] = Number.parseInt(args[++i], 10);
  } else {
    positional.push(a);
  }
}
if (positional.length !== 2 || Object.values(opts).some((v) => !Number.isFinite(v))) {
  process.stderr.write("usage: shot.mjs <url> <out.png> [--width N] [--height N] [--wait ms] [--exempt rects.json]\n");
  process.exit(2);
}
const [url, out] = positional;

const pw = await loadPlaywright();
const browser = await pw.chromium.launch({ headless: true });
try {
  const page = await browser.newPage({
    viewport: { width: opts.width, height: opts.height },
    deviceScaleFactor: 1,
  });
  await page.goto(url, { waitUntil: "load" });
  await page.waitForTimeout(opts.wait);
  await page.screenshot({ path: out });
  if (exempt) {
    const rects = await page.evaluate(() => {
      const out = [];
      const add = (kind, r) => {
        if (r.width > 0 && r.height > 0) out.push({ kind, x: r.left, y: r.top, w: r.width, h: r.height });
      };
      const walker = document.createTreeWalker(document.body ?? document.documentElement, NodeFilter.SHOW_TEXT);
      for (let n = walker.nextNode(); n; n = walker.nextNode()) {
        if (!n.data.trim()) continue;
        const range = document.createRange();
        range.selectNodeContents(n);
        for (const r of range.getClientRects()) add("text", r);
      }
      for (const el of document.querySelectorAll("input, button, select, textarea")) {
        for (const r of el.getClientRects()) add("widget", r);
      }
      return out;
    });
    fs.writeFileSync(exempt, JSON.stringify(rects, null, 1) + "\n");
  }
} finally {
  await browser.close();
}
