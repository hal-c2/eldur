// Records what Chromium reports for the pages `flow_edges_e2e.rs` converts
// (`*.html` here): the box of every element with an id, and for an element
// marked `data-lines` the top and left of each of its line boxes (its text's
// client rects, merged by line), relative to the element.
//
//   node crates/eldur_convert/tests/flow_edges/gen.mjs
//
// writes `chromium.json`. Regenerate it; never edit it by hand.

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, "../../../..");
const { loadPlaywright } = await import(path.join(root, "tools/visual/playwright.mjs"));
const { writeRecording, trackPending, settle } = await import(path.join(root, "tools/visual/record.mjs"));

const { chromium } = await loadPlaywright();
const browser = await chromium.launch();
const page = await browser.newPage({
  viewport: { width: 1280, height: 800 },
  deviceScaleFactor: 1,
});
await trackPending(page);
const out = {};
for (const file of fs.readdirSync(here).filter((f) => f.endsWith(".html")).sort()) {
  const name = file.slice(0, -5);
  await page.goto("file://" + path.join(here, file), { waitUntil: "load" });
  await settle(page);
  out[name] = await page.evaluate(() => {
    const boxes = {};
    for (const e of document.querySelectorAll("[id]")) {
      const r = e.getBoundingClientRect();
      boxes[e.id] = [r.x, r.y, r.width, r.height];
    }
    const lines = {};
    for (const e of document.querySelectorAll("[data-lines]")) {
      const at = e.getBoundingClientRect();
      const found = [];
      const walker = document.createTreeWalker(e, NodeFilter.SHOW_TEXT);
      for (let t = walker.nextNode(); t; t = walker.nextNode()) {
        const range = document.createRange();
        range.selectNodeContents(t);
        for (const r of range.getClientRects()) {
          if (r.width === 0) continue;
          const y = Math.round(r.y - at.y);
          const same = found.find((l) => Math.abs(l.y - y) < 1);
          if (same) same.left = Math.min(same.left, r.x - at.x);
          else found.push({ y, left: r.x - at.x });
        }
      }
      lines[e.id] = found.sort((a, b) => a.y - b.y).map((l) => [l.y, l.left]);
    }
    return { boxes, lines };
  });
}
await browser.close();
writeRecording(path.join(here, "chromium.json"), JSON.stringify(out, null, 1) + "\n");
