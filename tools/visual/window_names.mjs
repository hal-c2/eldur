#!/usr/bin/env node
/**
 * Chromium oracle for the names a script reaches on the global object: every
 * property of a blank page's window and of its prototype chain, one per line,
 * sorted. HTML's named access to an element comes after these, so eldur_js
 * reads them (crates/eldur_js/src/window_names.txt) to tell an element's id
 * from a browser global.
 *
 * Usage:
 *   node tools/visual/window_names.mjs > crates/eldur_js/src/window_names.txt
 */

import { loadPlaywright } from "./playwright.mjs";

const { chromium } = await loadPlaywright();
const browser = await chromium.launch();
try {
  const page = await browser.newPage();
  await page.setContent("<!DOCTYPE html>");
  const names = await page.evaluate(() => {
    const seen = new Set();
    for (let o = window; o; o = Object.getPrototypeOf(o)) {
      for (const n of Object.getOwnPropertyNames(o)) seen.add(n);
    }
    return [...seen].filter((n) => /^[A-Za-z_$][\w$]*$/.test(n)).sort();
  });
  process.stdout.write(names.join("\n") + "\n");
} finally {
  await browser.close();
}
