// Records Chromium for `font_face_e2e.rs`: `page.html` with `box.ttf` (the
// corpus copy of the font `support/box_font.rs` writes), `broken.ttf` (its
// first 12 bytes) and no `missing.ttf`. For each `[data-pixel]` element its
// text's width, the first face Chromium rendered it with, and the real pixels
// of a screenshot at each `dx,dy`, from the element's top left.
//
//   node crates/eldur_convert/tests/font_face/gen.mjs
//
// writes `chromium.json`. Regenerate it; never edit it by hand.

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, "../../../..");
const { loadPlaywright } = await import(path.join(root, "tools/visual/playwright.mjs"));
const { writeRecording } = await import(path.join(root, "tools/visual/record.mjs"));

const font = fs.readFileSync(path.join(root, "tests/corpus/84-font-face/box.ttf"));
const files = {
  "/page.html": { body: fs.readFileSync(path.join(here, "page.html")), contentType: "text/html" },
  "/box.ttf": { body: font, contentType: "font/ttf" },
  "/broken.ttf": { body: font.subarray(0, 12), contentType: "font/ttf" },
};

const { chromium } = await loadPlaywright();
const browser = await chromium.launch();
const options = { viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 };
const page = await browser.newPage(options);
const decoder = await browser.newPage(options);
await page.route("http://eldur.test/**", (route) => {
  const file = files[new URL(route.request().url()).pathname];
  return file ? route.fulfill(file) : route.fulfill({ status: 404, body: "" });
});
const cdp = await page.context().newCDPSession(page);
await cdp.send("DOM.enable");
await cdp.send("CSS.enable");
await page.goto("http://eldur.test/page.html");
await page.evaluate(() => document.fonts.ready);
await page.waitForTimeout(100);

const elements = await page.evaluate(() =>
  [...document.querySelectorAll("[data-pixel]")].map((e) => {
    const range = document.createRange();
    range.selectNodeContents(e);
    return {
      id: e.id,
      text: e.textContent,
      x: e.offsetLeft,
      y: e.offsetTop,
      width: e.textContent ? range.getBoundingClientRect().width : null,
      points: e.dataset.pixel.split(" ").map((p) => p.split(",").map(Number)),
    };
  }),
);

const { root: doc } = await cdp.send("DOM.getDocument", { depth: -1 });
for (const e of elements) {
  const { nodeId } = await cdp.send("DOM.querySelector", { nodeId: doc.nodeId, selector: `#${e.id}` });
  const { fonts } = await cdp.send("CSS.getPlatformFontsForNode", { nodeId });
  e.face = fonts.length ? fonts[0].familyName : null;
}

const png = (await page.screenshot()).toString("base64");
const points = elements.flatMap((e) => e.points.map(([dx, dy]) => ({ x: e.x + dx, y: e.y + dy })));
const colors = await decoder.evaluate(
  async ({ png, points }) => {
    const blob = await (await fetch("data:image/png;base64," + png)).blob();
    const bitmap = await createImageBitmap(blob);
    const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
    const cx = canvas.getContext("2d");
    cx.drawImage(bitmap, 0, 0);
    return points.map((p) => [...cx.getImageData(p.x, p.y, 1, 1).data].slice(0, 3));
  },
  { png, points },
);
let at = 0;
for (const e of elements) {
  e.pixels = e.points.map(([dx, dy]) => ({ at: `${dx},${dy}`, x: e.x + dx, y: e.y + dy, rgb: colors[at++] }));
  delete e.points;
}

await browser.close();
writeRecording(path.join(here, "chromium.json"), JSON.stringify({ elements }, null, 2) + "\n");
