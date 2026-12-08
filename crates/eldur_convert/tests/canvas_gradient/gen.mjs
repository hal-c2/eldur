// Records what Chromium paints of the canvas for the pages
// `canvas_gradient_e2e.rs` converts (`*.html` here): the colour at each
// point the root's `data-points` lists (`x,y x,y`, in the window), from a
// screenshot at 1280×800.
//
//   node crates/eldur_convert/tests/canvas_gradient/gen.mjs
//
// writes `chromium.json`. Regenerate it; never edit it by hand.

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, "../../../..");
const { loadPlaywright } = await import(path.join(root, "tools/visual/playwright.mjs"));
const { writeRecording } = await import(path.join(root, "tools/visual/record.mjs"));

const { chromium } = await loadPlaywright();
const browser = await chromium.launch({ args: ["--disable-gpu"] });
const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
const decoder = await browser.newPage();
const out = {};
for (const file of fs.readdirSync(here).filter((f) => f.endsWith(".html")).sort()) {
  await page.goto("file://" + path.join(here, file), { waitUntil: "load" });
  const points = (await page.evaluate(() => document.documentElement.dataset.points))
    .split(" ")
    .map((p) => p.split(",").map(Number));
  const png = (await page.screenshot()).toString("base64");
  const colors = await decoder.evaluate(
    async ({ png, points }) => {
      const blob = await (await fetch("data:image/png;base64," + png)).blob();
      const bitmap = await createImageBitmap(blob);
      const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
      const cx = canvas.getContext("2d");
      cx.drawImage(bitmap, 0, 0);
      return points.map(([x, y]) => [...cx.getImageData(x, y, 1, 1).data].slice(0, 3));
    },
    { png, points },
  );
  out[file.slice(0, -5)] = points.map(([x, y], i) => [x, y, ...colors[i]]);
}
await browser.close();
writeRecording(path.join(here, "chromium.json"), JSON.stringify(out, null, 1).replace(/\n\s+(\d+,?)/g, " $1").replace(/\n\s+\]/g, " ]") + "\n");
