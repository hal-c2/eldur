// Turns the URL tokens inpage.js writes into a snapshot into copied assets
// and inlined sheets. A token is \u0001<kind><base64url>\u0002:
//   U  a URL to copy into assets/ (images, fonts, ...)
//   S  a sheet the page could not read (cross-origin): {href, media}
//   I  an @import'ed sheet the page could not read: its href

import { createHash } from "node:crypto";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";

const TOKEN = /\u0001([USI])([A-Za-z0-9_-]*)\u0002/g;

const decode = (b) => Buffer.from(b, "base64url").toString("utf8");
const encode = (s) => Buffer.from(s, "utf8").toString("base64url");
export const urlToken = (abs) => `\u0001U${encode(abs)}\u0002`;

const EXT_BY_TYPE = {
  "image/png": ".png",
  "image/jpeg": ".jpg",
  "image/gif": ".gif",
  "image/webp": ".webp",
  "image/avif": ".avif",
  "image/svg+xml": ".svg",
  "image/x-icon": ".ico",
  "font/woff": ".woff",
  "font/woff2": ".woff2",
  "application/font-woff": ".woff",
  "application/font-woff2": ".woff2",
  "font/ttf": ".ttf",
  "font/otf": ".otf",
  "text/css": ".css",
};

function extensionOf(url, contentType) {
  const fromPath = path.extname(new URL(url).pathname).toLowerCase();
  if (/^\.[a-z0-9]{1,6}$/.test(fromPath)) return fromPath;
  const type = (contentType || "").split(";")[0].trim().toLowerCase();
  return EXT_BY_TYPE[type] || "";
}

const CSS_URL = /url\(\s*(?:"((?:[^"\\]|\\.)*)"|'((?:[^'\\]|\\.)*)'|([^)"'\s]*))\s*\)/g;
const CSS_IMPORT_STRING = /@import\s+(["'])([^"']*)\1/g;

/** url()s of a sheet fetched in Node, as tokens to copy (like inpage.js). */
export function rewriteCssText(text, base) {
  return text
    .replace(CSS_IMPORT_STRING, (whole, q, href) => {
      try {
        return `@import url("${new URL(href, base).href}")`;
      } catch {
        return whole;
      }
    })
    .replace(CSS_URL, (whole, dq, sq, bare) => {
      const raw = (dq ?? sq ?? bare ?? "").trim();
      if (!raw || raw.startsWith("#") || /^(data|blob):/i.test(raw)) return whole;
      let abs;
      try {
        abs = new URL(raw, base).href;
      } catch {
        return whole;
      }
      if (!/^https?:|^file:/i.test(abs)) return whole;
      return `url("${urlToken(abs.split("#")[0])}")`;
    });
}

/**
 * Resolves tokens for many documents of one capture, downloading each URL
 * once. `request` is a Playwright APIRequestContext (the browser context's,
 * so cookies match); `assetsDir` is where copies go.
 */
/** The default cap on one asset's size (--max-asset-mb). */
export const MAX_ASSET_BYTES = 64 * 1024 * 1024;

const mib = (bytes) => `${Math.round((bytes / (1024 * 1024)) * 10) / 10} MiB`;

export class AssetStore {
  /**
   * `cookies(url)` gives the browser context's cookies for a URL and
   * `userAgent` its user agent, so an http(s) asset is fetched as the page
   * would have; `request` (a Playwright APIRequestContext) fetches the
   * other schemes. An asset larger than `maxAssetBytes` is left out.
   */
  constructor({ request, assetsDir, onFailure, cookies, userAgent, maxAssetBytes = MAX_ASSET_BYTES }) {
    this.request = request;
    this.cookies = cookies || (async () => []);
    this.userAgent = userAgent;
    this.maxAssetBytes = maxAssetBytes;
    this.assetsDir = assetsDir;
    this.onFailure = onFailure || (() => {});
    this.files = new Map(); // url -> Promise<file name | null>
    this.texts = new Map(); // url -> Promise<text | null>
    this.sheets = new Set(); // shared sheet file names
    this.bytes = 0;
  }

  async fetch(url) {
    if (/^https?:/i.test(url)) return this.fetchHttp(url);
    try {
      const res = await this.request.get(url, { timeout: 30000, failOnStatusCode: false });
      if (!res.ok()) {
        this.onFailure({ stage: "asset", url, message: `HTTP ${res.status()}` });
        return null;
      }
      return { body: await res.body(), type: res.headers()["content-type"] || "" };
    } catch (err) {
      this.onFailure({ stage: "asset", url, message: String(err.message || err).split("\n")[0] });
      return null;
    }
  }

  /**
   * Streams the body, stopping at the cap: Playwright's request reads a
   * whole response into memory before it returns, however large.
   */
  async fetchHttp(url) {
    const cap = this.maxAssetBytes;
    const tooLarge = () => {
      this.onFailure({ stage: "asset", url, message: `larger than ${mib(cap)}, the cap (--max-asset-mb)` });
      return null;
    };
    const abort = new AbortController();
    const timer = setTimeout(() => abort.abort(new Error("timed out after 30 s")), 30000);
    try {
      const headers = {};
      const cookies = await this.cookies(url);
      if (cookies.length) headers.cookie = cookies.map((c) => `${c.name}=${c.value}`).join("; ");
      if (this.userAgent) headers["user-agent"] = this.userAgent;
      const res = await fetch(url, { headers, signal: abort.signal, redirect: "follow" });
      if (!res.ok) {
        abort.abort();
        this.onFailure({ stage: "asset", url, message: `HTTP ${res.status}` });
        return null;
      }
      const type = res.headers.get("content-type") || "";
      if (Number(res.headers.get("content-length")) > cap) {
        abort.abort();
        return tooLarge();
      }
      const chunks = [];
      let size = 0;
      // Leaving the loop cancels the body; aborting inside it would throw.
      for await (const chunk of res.body) {
        size += chunk.length;
        if (size > cap) break;
        chunks.push(chunk);
      }
      if (size > cap) {
        abort.abort();
        return tooLarge();
      }
      return { body: Buffer.concat(chunks), type };
    } catch (err) {
      const cause = abort.signal.reason ?? err.cause ?? err;
      this.onFailure({ stage: "asset", url, message: String(cause.message || cause).split("\n")[0] });
      return null;
    } finally {
      clearTimeout(timer);
    }
  }

  copy(url) {
    if (!this.files.has(url)) {
      this.files.set(
        url,
        (async () => {
          const got = await this.fetch(url);
          if (!got) return null;
          const hash = createHash("sha256").update(got.body).digest("hex").slice(0, 16);
          const name = `${hash}${extensionOf(url, got.type)}`;
          await mkdir(this.assetsDir, { recursive: true });
          await writeFile(path.join(this.assetsDir, name), got.body);
          this.bytes += got.body.length;
          return name;
        })(),
      );
    }
    return this.files.get(url);
  }

  text(url) {
    if (!this.texts.has(url)) {
      this.texts.set(
        url,
        (async () => {
          const got = await this.fetch(url);
          return got ? got.body.toString("utf8") : null;
        })(),
      );
    }
    return this.texts.get(url);
  }

  /**
   * The document with every token resolved. `prefix` leads from the
   * document's directory to the capture's root ("../" for stories/).
   */
  async resolve(html, prefix) {
    let out = html;
    for (let pass = 0; pass < 4 && out.includes("\u0001"); pass += 1) {
      const found = new Map();
      for (const m of out.matchAll(TOKEN)) found.set(m[0], [m[1], m[2]]);
      const replacements = new Map();
      await Promise.all(
        [...found].map(async ([token, [kind, payload]]) => {
          replacements.set(token, await this.replacement(kind, payload, prefix));
        }),
      );
      out = out.replace(TOKEN, (token) => replacements.get(token) ?? token);
    }
    return out;
  }

  /**
   * Moves the document's head <style>s into assets/<hash>.css and links
   * them, so the same sheet is stored once per capture rather than once
   * per snapshot (--shared-sheets). Shadow roots keep theirs.
   */
  async shareSheets(html, prefix) {
    const end = html.indexOf("</head>");
    if (end < 0) return html;
    const head = html.slice(0, end);
    const pieces = [];
    let last = 0;
    for (const m of head.matchAll(/<style>([\s\S]*?)<\/style>/g)) {
      pieces.push(head.slice(last, m.index));
      // The sheet sits in assets/ next to what it references.
      const css = m[1].split(`${prefix}assets/`).join("");
      const name = `${createHash("sha256").update(css).digest("hex").slice(0, 16)}.css`;
      if (!this.sheets.has(name)) {
        this.sheets.add(name);
        await mkdir(this.assetsDir, { recursive: true });
        await writeFile(path.join(this.assetsDir, name), css);
        this.bytes += Buffer.byteLength(css);
      }
      pieces.push(`<link rel="stylesheet" href="${prefix}assets/${name}">`);
      last = m.index + m[0].length;
    }
    pieces.push(head.slice(last));
    return pieces.join("") + html.slice(end);
  }

  async replacement(kind, payload, prefix) {
    if (kind === "U") {
      const url = decode(payload);
      const name = await this.copy(url);
      return name ? `${prefix}assets/${name}` : url;
    }
    if (kind === "S") {
      const { href, media } = JSON.parse(decode(payload));
      const text = await this.text(href);
      if (text === null) {
        const m = media ? ` media="${media.replace(/"/g, "&quot;")}"` : "";
        return `<link rel="stylesheet" href="${href.replace(/"/g, "&quot;")}"${m}>`;
      }
      let css = rewriteCssText(text, href).replace(/<\/(style)/gi, "<\\/$1");
      if (media && media !== "all") css = `@media ${media} {\n${css}\n}`;
      return `<style>${css}</style>`;
    }
    // I: an unreadable @import, inlined when Node can fetch it.
    const href = decode(payload);
    const text = await this.text(href);
    if (text === null) return `@import url("${href}");`;
    return rewriteCssText(text, href).replace(/<\/(style)/gi, "<\\/$1");
  }
}
