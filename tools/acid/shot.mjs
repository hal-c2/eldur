#!/usr/bin/env node
/**
 * Chromium's picture of a page given by URL, at the viewport the harness uses.
 *
 * Usage: node tools/acid/shot.mjs <url> <out.png> [--width 1280] [--height 800] [--wait ms]
 *
 * Unlike tools/visual/render_html.mjs it loads a URL, fragment included (Acid2
 * is taken at `#top`), and waits a stated time after `load`: Acid3 scores
 * itself on timers for a few seconds after the page has loaded.
 */

import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const { loadPlaywright } = await import(
  pathToFileURL(path.join(here, "..", "visual", "playwright.mjs")).href
);

const args = process.argv.slice(2);
const positional = [];
const opts = { width: 1280, height: 800, wait: 1000 };
for (let i = 0; i < args.length; i++) {
  const a = args[i];
  if (a === "--width" || a === "--height" || a === "--wait") {
    opts[a.slice(2)] = Number.parseInt(args[++i], 10);
  } else {
    positional.push(a);
  }
}
if (positional.length !== 2 || Object.values(opts).some((v) => !Number.isFinite(v))) {
  process.stderr.write("usage: shot.mjs <url> <out.png> [--width N] [--height N] [--wait ms]\n");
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
} finally {
  await browser.close();
}
