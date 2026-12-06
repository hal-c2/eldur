// Records what Chromium's console says for the pages `media_e2e.rs` converts
// (`*.html` here): the lines starting "MD ". Permission prompts are answered
// yes, as a page that asks for a camera is granted one in Eldur; there is no
// fake device, so the machine's own devices are what the pages see.
//
//   node crates/eldur_convert/tests/media/gen.mjs
//
// writes `chromium.json`. Regenerate it; never edit it by hand.

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, "../../../..");
const { loadPlaywright } = await import(path.join(root, "tools/visual/playwright.mjs"));
const { writeRecording, drainConsole, requireLogged } = await import(path.join(root, "tools/visual/record.mjs"));

const { chromium } = await loadPlaywright();
const browser = await chromium.launch({
  // No GPU: headless Chromium's GPU process fails on some machines' drivers.
  args: ["--use-fake-ui-for-media-stream", "--autoplay-policy=no-user-gesture-required", "--disable-gpu"],
});
const page = await browser.newPage({
  viewport: { width: 1280, height: 800 },
  deviceScaleFactor: 1,
});
let log = [];
page.on("console", (m) => {
  if (m.text().startsWith("MD ")) log.push(m.text());
});
// A page that throws in Chromium would pin a broken expectation.
page.on("pageerror", (e) => {
  throw new Error(`page threw: ${e.message}`);
});
const out = {};
// A page that never logs "done" (sizes.html) is measured, not recorded.
const pages = fs
  .readdirSync(here)
  .filter((f) => f.endsWith(".html") && fs.readFileSync(path.join(here, f), "utf8").includes('L("done")'));
for (const file of pages.sort()) {
  log = [];
  // Every page says when it has finished: a device prompt or a player's
  // events are not timers a settle could wait for.
  const done = page.waitForEvent("console", { predicate: (m) => m.text() === "MD done", timeout: 30000 });
  await page.goto("file://" + path.join(here, file), { waitUntil: "load" });
  await done;
  await drainConsole(page);
  requireLogged(file, fs.readFileSync(path.join(here, file), "utf8"), log, "MD ");
  out[file.slice(0, -5)] = log;
}
await browser.close();
writeRecording(path.join(here, "chromium.json"), JSON.stringify(out, null, 1) + "\n");
