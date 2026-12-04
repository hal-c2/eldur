// Records Chromium for the pages `dom_api_e2e.rs` converts (`*.html` here):
// the console lines starting "T ", up to and including "T done", which every
// page logs last. Each page is loaded from a file:// URL beside its support
// files (the frames and objects it loads).
//
//   node crates/eldur_convert/tests/dom_api/gen.mjs [name ...]
//
// writes `chromium.json` (the named pages only, keeping the others').
// Regenerate it; never edit it by hand.

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, "../../../..");
const { loadPlaywright } = await import(path.join(root, "tools/visual/playwright.mjs"));
const { writeRecording, waitForLine } = await import(path.join(root, "tools/visual/record.mjs"));

const { chromium } = await loadPlaywright();
const browser = await chromium.launch({ args: ["--allow-file-access-from-files"] });
const out = path.join(here, "chromium.json");
const recorded = fs.existsSync(out) ? JSON.parse(fs.readFileSync(out, "utf8")) : {};
const wanted = process.argv.slice(2);
const pages = fs
  .readdirSync(here)
  .filter((f) => f.endsWith(".html") && !f.startsWith("_"))
  .map((f) => f.slice(0, -5))
  .filter((n) => wanted.length === 0 || wanted.includes(n))
  .sort();

for (const name of pages) {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
  const log = [];
  page.on("console", (m) => {
    if (m.text().startsWith("T ")) log.push(m.text());
  });
  page.on("pageerror", (e) => {
    throw new Error(`${name} threw: ${e.message}`);
  });
  const done = waitForLine(page, "T done");
  await page.goto(pathToFileURL(path.join(here, `${name}.html`)).href);
  await done;
  recorded[name] = log;
  await page.close();
}
await browser.close();
const sorted = Object.fromEntries(Object.keys(recorded).sort().map((k) => [k, recorded[k]]));
writeRecording(out, JSON.stringify(sorted, null, 2) + "\n");
