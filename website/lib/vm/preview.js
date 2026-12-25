// Parent-mediated preview of a guest loopback HTTP port.
//
// Guest HTML is never inserted into the host document. The parent fetches the
// entry document and its same-port static resources through the controlled VM
// client, inlines them into a self-contained document, and mounts that document
// in an opaque-origin sandboxed iframe (`sandbox="allow-scripts allow-forms"`
// plus a restrictive CSP; native form actions stay blocked by CSP
// form-action 'none' and the runtime intercepts submissions). Dynamic
// fetch/XHR requests, links and GET/urlencoded POST forms are bridged over a
// token-checked postMessage channel; the iframe has no network or host-origin
// access of its own.

import { parseSiteAppearance } from "./preview-site.js";
import { isFramingBlocked, renderGuestResponse } from "./sandbox.js";

export const PREVIEW_LIMITS = Object.freeze({
  MAX_CONCURRENT_REQUESTS: 4,
  MAX_RESPONSE_BYTES: 1024 * 1024,
  MAX_REQUEST_BYTES: 64 * 1024,
  MAX_PATH_BYTES: 4096,
  MAX_HEADERS: 32,
  MAX_HEADER_VALUE_BYTES: 8 * 1024,
  MAX_ASSETS: 32,
  MAX_TOTAL_ASSET_BYTES: 8 * 1024 * 1024,
  MAX_INLINE_REFERENCES: 128,
  MAX_INLINE_BYTES: 12 * 1024 * 1024,
  MAX_DOCUMENT_BYTES: 16 * 1024 * 1024,
  MAX_PENDING_RUNTIME_REQUESTS: 16,
  MAX_QUEUED_REQUESTS: 48,
  MAX_CSS_DEPTH: 4,
  REQUEST_TIMEOUT_MS: 20000,
  LOAD_TIMEOUT_MS: 30000,
});

const PREVIEW_LOAD_CHECK_MS = 250;

// `srcdoc` documents inherit the embedding page's base URL, so relative
// navigations would otherwise resolve to the outer site and nest it in the
// preview iframe. Give the guest its own unresolvable base and map requests
// built from it back to the guest port in the runtime.
export const PREVIEW_BASE_ORIGIN = "http://nxa-preview.invalid";

export const PREVIEW_CSP = [
  "default-src 'none'",
  "script-src 'unsafe-inline'",
  "style-src 'unsafe-inline'",
  "img-src data: blob:",
  "font-src data:",
  "media-src data: blob:",
  "connect-src 'none'",
  "frame-src 'none'",
  "object-src 'none'",
  "worker-src 'none'",
  "manifest-src 'none'",
  "form-action 'none'",
  `base-uri ${PREVIEW_BASE_ORIGIN}`,
].join("; ");

const FORBIDDEN_REQUEST_HEADERS = new Set([
  "host",
  "connection",
  "content-length",
  "transfer-encoding",
  "upgrade",
  "proxy-connection",
  "keep-alive",
  "proxy-authorization",
  "origin",
  "referer",
  "accept-encoding",
]);

const BLOCKED_ELEMENTS = "iframe, frame, frameset, object, embed, applet, portal";
const RESOURCE_ATTRS = [
  ["img", "src"],
  ["input[type=\"image\"]", "src"],
  ["video", "poster"],
  ["video", "src"],
  ["audio", "src"],
  ["source", "src"],
  ["track", "src"],
];
const SRCSET_SELECTOR = "img[srcset], source[srcset]";
const IMPORT_RE = /@import\s+(?:url\(\s*(?:"([^"]*)"|'([^']*)'|([^)\s]+))\s*\)|"([^"]*)"|'([^']*)')\s*([^;]*);/gi;
const CSS_URL_RE = /url\(\s*(?:"([^"]*)"|'([^']*)'|([^)'"\s]+))\s*\)/gi;

function header(headers, name) {
  if (!headers || typeof headers !== "object") return "";
  const lower = name.toLowerCase();
  for (const [key, value] of Object.entries(headers)) {
    if (key.toLowerCase() === lower) return String(value ?? "");
  }
  return "";
}

function abortError(message = "guest preview request aborted") {
  const error = new Error(message);
  error.name = "AbortError";
  return error;
}

function isAbortError(error) {
  return Boolean(error && typeof error === "object" && error.name === "AbortError");
}

function randomToken() {
  if (globalThis.crypto?.randomUUID) return globalThis.crypto.randomUUID();
  return `${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}`;
}

function concatBytes(chunks, totalLength) {
  const out = new Uint8Array(totalLength);
  let offset = 0;
  for (const chunk of chunks) {
    out.set(chunk, offset);
    offset += chunk.length;
  }
  return out;
}

function utf8ByteLength(text) {
  let bytes = 0;
  for (let index = 0; index < text.length; index += 1) {
    const code = text.charCodeAt(index);
    if (code < 0x80) {
      bytes += 1;
    } else if (code < 0x800) {
      bytes += 2;
    } else if (code >= 0xd800 && code <= 0xdbff && index + 1 < text.length) {
      const next = text.charCodeAt(index + 1);
      if (next >= 0xdc00 && next <= 0xdfff) {
        bytes += 4;
        index += 1;
      } else {
        bytes += 3;
      }
    } else {
      bytes += 3;
    }
  }
  return bytes;
}

/**
 * Resolve a path or relative URL against the active guest port.
 * Returns `/path?query` or null for external origins and malformed input.
 * @param {number} port
 * @param {string} reference
 * @param {string} [basePath]
 */
export function resolvePreviewPath(port, reference, basePath = "/") {
  if (!Number.isInteger(port) || port < 1 || port > 65535) return null;
  const origin = `http://127.0.0.1:${port}`;
  let base;
  try {
    base = new URL(basePath || "/", origin);
  } catch {
    return null;
  }
  let url;
  try {
    url = new URL(String(reference ?? ""), base);
  } catch {
    return null;
  }
  if (url.protocol !== "http:" || url.origin !== origin) return null;
  const path = `${url.pathname}${url.search}`;
  if (
    path.length === 0
    || path.length > PREVIEW_LIMITS.MAX_PATH_BYTES
    || /[\r\n\0 ]/.test(path)
  ) {
    return null;
  }
  return path;
}

export class GuestRequestPool {
  constructor(client, maxConcurrent = PREVIEW_LIMITS.MAX_CONCURRENT_REQUESTS) {
    this.client = client;
    this.maxConcurrent = Math.max(1, maxConcurrent);
    this.active = 0;
    this.queue = [];
    this.entries = new Set();
    this.disposed = false;
  }

  run(request, { signal, timeoutMs = PREVIEW_LIMITS.REQUEST_TIMEOUT_MS } = {}) {
    if (this.disposed) return Promise.reject(abortError("guest preview is closed"));
    if (signal?.aborted) return Promise.reject(abortError());
    if (this.queue.length >= PREVIEW_LIMITS.MAX_QUEUED_REQUESTS) {
      return Promise.reject(new Error("guest preview request queue is full"));
    }
    return new Promise((resolve, reject) => {
      const entry = {
        request,
        signal,
        deadline: performance.now() + timeoutMs,
        active: false,
        stream: null,
        settled: false,
        timer: null,
        onAbort: null,
      };
      entry.finish = (error, result) => {
        if (entry.settled) return;
        entry.settled = true;
        this.#cleanup(entry);
        if (entry.active) this.active -= 1;
        if (error) reject(error);
        else resolve(result);
        this.#pump();
      };
      entry.onAbort = () => this.#abort(entry, abortError());
      signal?.addEventListener("abort", entry.onAbort, { once: true });
      entry.timer = setTimeout(() => {
        this.#abort(entry, abortError("guest preview request timed out"));
      }, timeoutMs);
      this.entries.add(entry);
      this.queue.push(entry);
      this.#pump();
    });
  }

  dispose() {
    if (this.disposed) return;
    this.disposed = true;
    for (const entry of [...this.entries]) {
      this.#abort(entry, abortError("guest preview closed"));
    }
  }

  #cleanup(entry) {
    if (entry.timer) {
      clearTimeout(entry.timer);
      entry.timer = null;
    }
    if (entry.signal && entry.onAbort) {
      entry.signal.removeEventListener("abort", entry.onAbort);
    }
    this.entries.delete(entry);
  }

  #abort(entry, error) {
    if (entry.settled) return;
    if (!entry.active) {
      const index = this.queue.indexOf(entry);
      if (index >= 0) this.queue.splice(index, 1);
    }
    void entry.stream?.cancel().catch(() => {});
    entry.finish(error);
  }

  #pump() {
    while (
      !this.disposed
      && this.active < this.maxConcurrent
      && this.queue.length > 0
    ) {
      const entry = this.queue.shift();
      entry.active = true;
      this.active += 1;
      void this.#start(entry);
    }
  }

  async #start(entry) {
    try {
      const timeoutMs = Math.ceil(entry.deadline - performance.now());
      if (timeoutMs <= 0) throw abortError("guest preview request timed out");
      const stream = await this.client.openStream(entry.request, { timeoutMs });
      if (entry.settled) {
        void stream.cancel().catch(() => {});
        return;
      }
      entry.stream = stream;
      const chunks = [];
      let total = 0;
      for (;;) {
        const chunk = await stream.read();
        if (entry.settled) return;
        if (chunk === null) break;
        total += chunk.length;
        if (total > PREVIEW_LIMITS.MAX_RESPONSE_BYTES) {
          this.#abort(entry, new Error("guest preview response is too large"));
          return;
        }
        chunks.push(chunk);
      }
      entry.finish(null, {
        status: stream.status,
        headers: stream.headers ?? {},
        body: concatBytes(chunks, total),
      });
    } catch (error) {
      entry.finish(error);
    }
  }
}

function decodeText(body, headers) {
  const contentType = header(headers, "content-type");
  const match = /charset\s*=\s*"?([^";\s]+)"?/i.exec(contentType);
  const encoding = match?.[1] || "utf-8";
  try {
    return new TextDecoder(encoding, { fatal: false }).decode(body);
  } catch {
    return new TextDecoder("utf-8", { fatal: false }).decode(body);
  }
}

function mimeFromPath(path) {
  const clean = String(path || "").split(/[?#]/, 1)[0].toLowerCase();
  const dot = clean.lastIndexOf(".");
  const ext = dot >= 0 ? clean.slice(dot + 1) : "";
  const types = {
    html: "text/html",
    htm: "text/html",
    css: "text/css",
    js: "text/javascript",
    mjs: "text/javascript",
    json: "application/json",
    map: "application/json",
    txt: "text/plain",
    xml: "application/xml",
    svg: "image/svg+xml",
    png: "image/png",
    jpg: "image/jpeg",
    jpeg: "image/jpeg",
    gif: "image/gif",
    webp: "image/webp",
    avif: "image/avif",
    ico: "image/x-icon",
    woff: "font/woff",
    woff2: "font/woff2",
    ttf: "font/ttf",
    otf: "font/otf",
    mp3: "audio/mpeg",
    wav: "audio/wav",
    ogg: "audio/ogg",
    mp4: "video/mp4",
    webm: "video/webm",
    wasm: "application/wasm",
    pdf: "application/pdf",
  };
  return types[ext] || "application/octet-stream";
}

function mimeType(headers, path) {
  const raw = header(headers, "content-type").split(";", 1)[0].trim().toLowerCase();
  if (/^[a-z0-9.+-]+\/[a-z0-9.+-]+$/.test(raw)) {
    return raw === "application/octet-stream" ? mimeFromPath(path) : raw;
  }
  return mimeFromPath(path);
}

function toBase64(bytes) {
  const parts = [];
  const chunkSize = 0x8000;
  for (let offset = 0; offset < bytes.length; offset += chunkSize) {
    const end = Math.min(bytes.length, offset + chunkSize);
    let part = "";
    for (let index = offset; index < end; index += 1) {
      part += String.fromCharCode(bytes[index]);
    }
    parts.push(part);
  }
  return btoa(parts.join(""));
}

function escapeStyleText(text) {
  return text.replace(/<\/style/gi, "<\\/style");
}

function escapeScriptText(text) {
  return text.replace(/<\/script/gi, "<\\/script");
}

async function replaceAsync(text, regex, replacer) {
  const matches = [];
  text.replace(new RegExp(regex.source, regex.flags), (...args) => {
    matches.push(args);
    return args[0];
  });
  if (matches.length === 0) return text;
  const replacements = await Promise.all(matches.map((args) => replacer(...args)));
  let index = 0;
  return text.replace(new RegExp(regex.source, regex.flags), () => replacements[index++]);
}

export class PreviewAssets {
  constructor({ pool, port, signal }) {
    this.pool = pool;
    this.port = port;
    this.signal = signal;
    this.count = 0;
    this.totalBytes = 0;
    this.inlineReferences = 0;
    this.inlineBytes = 0;
    this.cache = new Map();
    this.dataUrls = new Map();
  }

  resolve(reference, basePath = "/") {
    return resolvePreviewPath(this.port, reference, basePath);
  }

  #claimReference() {
    if (this.inlineReferences >= PREVIEW_LIMITS.MAX_INLINE_REFERENCES) {
      throw new Error("guest preview inline reference limit reached");
    }
    this.inlineReferences += 1;
  }

  #claimBytes(bytes) {
    if (this.inlineBytes + bytes > PREVIEW_LIMITS.MAX_INLINE_BYTES) {
      throw new Error("guest preview inline size limit reached");
    }
    this.inlineBytes += bytes;
  }

  async load(path, accept = "*/*") {
    const cached = this.cache.get(path);
    if (cached) return cached;
    if (this.count >= PREVIEW_LIMITS.MAX_ASSETS) {
      throw new Error("guest preview asset limit reached");
    }
    if (this.totalBytes >= PREVIEW_LIMITS.MAX_TOTAL_ASSET_BYTES) {
      throw new Error("guest preview asset size limit reached");
    }
    this.count += 1;
    const promise = this.pool.run(
      { port: this.port, method: "GET", path, headers: accept ? { accept } : {} },
      { signal: this.signal, timeoutMs: PREVIEW_LIMITS.REQUEST_TIMEOUT_MS },
    ).then((response) => {
      if (response.status < 200 || response.status >= 300) {
        throw new Error(`HTTP ${response.status}`);
      }
      this.totalBytes += response.body.length;
      if (this.totalBytes > PREVIEW_LIMITS.MAX_TOTAL_ASSET_BYTES) {
        throw new Error("guest preview asset size limit reached");
      }
      return response;
    });
    this.cache.set(path, promise);
    promise.catch(() => {
      if (this.cache.get(path) === promise) this.cache.delete(path);
    });
    return promise;
  }

  async loadText(path, accept) {
    this.#claimReference();
    const response = await this.load(path, accept);
    const text = decodeText(response.body, response.headers);
    // Charge each copy before expansion; nested imports charge their own source.
    this.#claimBytes(utf8ByteLength(text));
    return text;
  }

  async loadDataUrl(path) {
    this.#claimReference();
    const response = await this.load(path);
    const prefix = `data:${mimeType(response.headers, path)};base64,`;
    this.#claimBytes(prefix.length + 4 * Math.ceil(response.body.length / 3));
    // The download is shared via load(). Check and fill this cache without
    // yielding so concurrent references also share the encoded string.
    const cached = this.dataUrls.get(path);
    if (cached !== undefined) return cached;
    const url = prefix + toBase64(response.body);
    this.dataUrls.set(path, url);
    return url;
  }
}

export async function processCss(
  cssText,
  cssPath,
  assets,
  depth,
  allowImports,
  importStack = new Set(),
) {
  const stack = new Set(importStack);
  if (cssPath) stack.add(cssPath);
  let text = cssText;
  if (allowImports && depth < PREVIEW_LIMITS.MAX_CSS_DEPTH) {
    text = await replaceAsync(text, IMPORT_RE, async (match, dq, sq, bare, dq2, sq2, mediaRaw) => {
      const reference = dq ?? sq ?? bare ?? dq2 ?? sq2 ?? "";
      const media = String(mediaRaw || "").trim();
      const importPath = assets.resolve(reference, cssPath);
      if (!importPath || stack.has(importPath)) return "";
      try {
        const imported = await assets.loadText(importPath, "text/css,*/*;q=0.1");
        const processed = await processCss(imported, importPath, assets, depth + 1, true, stack);
        if (!processed.trim()) return "";
        if (media && media.toLowerCase() !== "all") return `@media ${media} {\n${processed}\n}`;
        return processed;
      } catch (error) {
        if (isAbortError(error)) throw error;
        return "";
      }
    });
  }
  return replaceAsync(text, CSS_URL_RE, async (match, dq, sq, bare) => {
    const reference = String(dq ?? sq ?? bare ?? "").trim();
    if (!reference || reference.startsWith("data:") || reference.startsWith("#")) return match;
    const assetPath = assets.resolve(reference, cssPath);
    if (!assetPath) return 'url("data:,")';
    try {
      const inline = await assets.loadDataUrl(assetPath);
      return `url("${inline}")`;
    } catch (error) {
      if (isAbortError(error)) throw error;
      return 'url("data:,")';
    }
  });
}

function parseSrcset(value) {
  if (String(value).includes("data:")) return null;
  const candidates = [];
  for (const part of String(value).split(",")) {
    const trimmed = part.trim();
    if (!trimmed) continue;
    const space = trimmed.search(/\s/);
    const url = space === -1 ? trimmed : trimmed.slice(0, space);
    const descriptor = space === -1 ? "" : trimmed.slice(space).trim();
    if (!url) return null;
    candidates.push({ url, descriptor });
  }
  return candidates.length > 0 ? candidates : null;
}

async function transformHtml(html, { port, path, assets, token }) {
  const documentNode = new DOMParser().parseFromString(html, "text/html");
  const root = documentNode.documentElement;
  const head = documentNode.head || documentNode.createElement("head");
  const body = documentNode.body || documentNode.createElement("body");
  if (!documentNode.head) root.insertBefore(head, root.firstChild);
  if (!documentNode.body) root.appendChild(body);

  for (const element of documentNode.querySelectorAll(BLOCKED_ELEMENTS)) element.remove();
  for (const base of documentNode.querySelectorAll("base")) base.remove();
  for (const meta of documentNode.querySelectorAll("meta[http-equiv]")) {
    const equiv = (meta.getAttribute("http-equiv") || "").trim().toLowerCase();
    if (equiv === "refresh" || equiv === "content-security-policy") meta.remove();
  }
  for (const element of documentNode.querySelectorAll("[ping]")) element.removeAttribute("ping");

  const tasks = [];
  const deferredScripts = [];
  let scriptError;

  for (const link of [...documentNode.querySelectorAll("link")]) {
    const rel = (link.getAttribute("rel") || "").toLowerCase().split(/\s+/);
    const href = link.getAttribute("href");
    if (!rel.includes("stylesheet") || !href) {
      link.remove();
      continue;
    }
    const rawHref = href.trim();
    if (rawHref.startsWith("data:") || rawHref.startsWith("blob:")) {
      link.remove();
      continue;
    }
    const cssPath = assets.resolve(rawHref, path);
    if (!cssPath) {
      link.remove();
      continue;
    }
    tasks.push((async () => {
      try {
        const css = await assets.loadText(cssPath, "text/css,*/*;q=0.1");
        const processed = await processCss(css, cssPath, assets, 0, true);
        const style = documentNode.createElement("style");
        const media = link.getAttribute("media");
        if (media) style.setAttribute("media", media);
        style.textContent = escapeStyleText(processed);
        link.replaceWith(style);
      } catch (error) {
        if (isAbortError(error)) throw error;
        link.remove();
      }
    })());
  }

  for (const style of [...documentNode.querySelectorAll("style")]) {
    tasks.push((async () => {
      const processed = await processCss(style.textContent || "", path, assets, 0, true);
      style.textContent = escapeStyleText(processed);
    })());
  }

  for (const element of [...documentNode.querySelectorAll("[style]")]) {
    const css = element.getAttribute("style") || "";
    if (!/url\(/i.test(css)) continue;
    tasks.push((async () => {
      try {
        const processed = await processCss(css, path, assets, PREVIEW_LIMITS.MAX_CSS_DEPTH, false);
        element.setAttribute("style", processed);
      } catch (error) {
        if (isAbortError(error)) throw error;
      }
    })());
  }

  for (const [selector, attr] of RESOURCE_ATTRS) {
    for (const element of [...documentNode.querySelectorAll(`${selector}[${attr}]`)]) {
      const value = (element.getAttribute(attr) || "").trim();
      if (!value) {
        element.removeAttribute(attr);
        continue;
      }
      if (value.startsWith("data:") || value.startsWith("blob:")) continue;
      const assetPath = assets.resolve(value, path);
      if (!assetPath) {
        element.removeAttribute(attr);
        continue;
      }
      tasks.push((async () => {
        try {
          const inline = await assets.loadDataUrl(assetPath);
          element.setAttribute(attr, inline);
        } catch (error) {
          if (isAbortError(error)) throw error;
          element.removeAttribute(attr);
        }
      })());
    }
  }

  for (const element of [...documentNode.querySelectorAll(SRCSET_SELECTOR)]) {
    const value = element.getAttribute("srcset") || "";
    const candidates = parseSrcset(value);
    if (!candidates) {
      element.removeAttribute("srcset");
      continue;
    }
    tasks.push((async () => {
      const resolved = await Promise.all(candidates.map(async (candidate) => {
        if (candidate.url.startsWith("data:") || candidate.url.startsWith("blob:")) return null;
        const assetPath = assets.resolve(candidate.url, path);
        if (!assetPath) return null;
        try {
          const inline = await assets.loadDataUrl(assetPath);
          return { url: inline, descriptor: candidate.descriptor };
        } catch (error) {
          if (isAbortError(error)) throw error;
          return null;
        }
      }));
      const usable = resolved.filter(Boolean);
      if (usable.length === 0) {
        element.removeAttribute("srcset");
        return;
      }
      element.setAttribute(
        "srcset",
        usable.map((candidate) => candidate.descriptor
          ? `${candidate.url} ${candidate.descriptor}`
          : candidate.url).join(", "),
      );
    })());
  }

  for (const script of [...documentNode.querySelectorAll("script[src]")]) {
    const src = (script.getAttribute("src") || "").trim();
    if (!src || src.startsWith("data:") || src.startsWith("blob:")) {
      scriptError ??= "External scripts need a URL on the selected guest port.";
      script.remove();
      continue;
    }
    const scriptPath = assets.resolve(src, path);
    if (!scriptPath) {
      scriptError ??= "External scripts need a URL on the selected guest port.";
      script.remove();
      continue;
    }
    const isDefer = script.hasAttribute("defer");
    const isAsync = script.hasAttribute("async");
    const deferEntry = isDefer && !isAsync ? { script, loaded: false } : null;
    if (deferEntry) deferredScripts.push(deferEntry);
    tasks.push((async () => {
      try {
        const code = await assets.loadText(scriptPath, "application/javascript,text/javascript,*/*;q=0.1");
        script.removeAttribute("src");
        script.removeAttribute("integrity");
        script.removeAttribute("crossorigin");
        script.removeAttribute("referrerpolicy");
        script.removeAttribute("defer");
        script.removeAttribute("async");
        script.textContent = escapeScriptText(code);
        if (deferEntry) deferEntry.loaded = true;
        else if (isAsync && script.parentNode === head) body.appendChild(script);
      } catch (error) {
        if (isAbortError(error)) throw error;
        scriptError ??= `Could not load ${scriptPath.split("?")[0]}: ${error.message}`;
        script.remove();
      }
    })());
  }

  await Promise.all(tasks);
  for (const entry of deferredScripts) {
    if (entry.loaded) body.appendChild(entry.script);
  }

  const csp = documentNode.createElement("meta");
  csp.setAttribute("http-equiv", "Content-Security-Policy");
  csp.setAttribute("content", PREVIEW_CSP);
  const base = documentNode.createElement("base");
  base.setAttribute("href", `${PREVIEW_BASE_ORIGIN}${path}`);
  const runtime = documentNode.createElement("script");
  runtime.setAttribute("data-nxa-preview-runtime", "");
  runtime.textContent = buildRuntimeScript({
    port,
    path,
    token,
    baseOrigin: PREVIEW_BASE_ORIGIN,
    hostOrigin: typeof globalThis.location?.origin === "string" ? globalThis.location.origin : "",
    scriptError: scriptError?.slice(0, 300),
  });
  head.insertBefore(runtime, head.firstChild);
  head.insertBefore(base, head.firstChild);
  head.insertBefore(csp, head.firstChild);
  const transformedHtml = `<!doctype html>\n${root.outerHTML}`;
  if (utf8ByteLength(transformedHtml) > PREVIEW_LIMITS.MAX_DOCUMENT_BYTES) {
    throw new Error("guest preview document is too large");
  }
  return {
    html: transformedHtml,
    assets: assets.count,
  };
}

function sanitizeRuntimeHeaders(raw) {
  if (raw === undefined || raw === null) return {};
  if (typeof raw !== "object" || Array.isArray(raw)) {
    throw new Error("invalid request headers");
  }
  const entries = Object.entries(raw);
  if (entries.length > PREVIEW_LIMITS.MAX_HEADERS) {
    throw new Error("too many request headers");
  }
  const headers = {};
  for (const [rawName, rawValue] of entries) {
    const name = String(rawName).toLowerCase();
    if (!/^[!#$%&'*+.^_`|~0-9a-z-]+$/.test(name) || name.length > 128) {
      throw new Error("invalid request header name");
    }
    if (typeof rawValue !== "string"
        || rawValue.length > PREVIEW_LIMITS.MAX_HEADER_VALUE_BYTES
        || /[\r\n\0]/.test(rawValue)) {
      throw new Error("invalid request header value");
    }
    if (FORBIDDEN_REQUEST_HEADERS.has(name) || name.startsWith("sec-")) continue;
    headers[name] = rawValue;
  }
  return headers;
}

export class GuestPreviewSession {
  constructor({ client, container, port, title = "Guest preview", onNavigate = null }) {
    if (!client || !container) throw new TypeError("client and container are required");
    this.client = client;
    this.container = container;
    this.port = port;
    this.title = title;
    this.onNavigate = onNavigate;
    this.onTheme = null;
    this.onSite = null;
    this.effects = null;
    this.siteTimer = null;
    this.pendingSite = null;
    this.siteLayout = null;
    this.watchingLayout = false;
    this.visualsPaused = false;
    this.themeTimer = null;
    this.pendingTheme = null;
    this.pool = new GuestRequestPool(client, PREVIEW_LIMITS.MAX_CONCURRENT_REQUESTS);
    this.generation = 0;
    this.frame = null;
    this.token = "";
    this.currentPath = "/";
    this.loadAbort = null;
    this.runtime = new Map();
    this.loadCheck = null;
    this.disposed = false;
    this.onMessage = (event) => this.#handleMessage(event);
    window.addEventListener("message", this.onMessage);
  }

  dispose() {
    if (this.disposed) return;
    this.disposed = true;
    this.generation += 1;
    this.loadAbort?.abort();
    this.loadAbort = null;
    this.#cancelRuntime();
    window.removeEventListener("message", this.onMessage);
    this.pool.dispose();
    this.frame?.remove();
    this.frame = null;
    this.token = "";
    this.container.replaceChildren();
  }

  async load(path) {
    if (this.disposed) throw abortError("guest preview closed");
    const generation = ++this.generation;
    this.loadAbort?.abort();
    this.#cancelRuntime();
    this.watchingLayout = false;
    this.token = "";
    const controller = new AbortController();
    this.loadAbort = controller;
    const normalized = resolvePreviewPath(this.port, path, "/");
    if (!normalized) {
      throw new Error("Enter a path on the selected guest port.");
    }
    const response = await this.pool.run(
      {
        port: this.port,
        method: "GET",
        path: normalized,
        headers: { accept: "text/html,application/xhtml+xml,text/plain;q=0.9,*/*;q=0.8" },
      },
      { signal: controller.signal, timeoutMs: PREVIEW_LIMITS.LOAD_TIMEOUT_MS },
    );
    return this.#renderResponse(response, normalized, generation, controller, { allowWelcome: true });
  }

  async #renderResponse(response, normalized, generation, controller, { allowWelcome = false } = {}) {
    if (this.disposed || generation !== this.generation) {
      throw abortError("guest preview was superseded");
    }
    const contentType = header(response.headers, "content-type").toLowerCase();
    const isHtml = contentType.includes("text/html") || contentType.includes("application/xhtml+xml");
    const welcome = allowWelcome && this.port === 8000 && normalized === "/" && response.status === 404;
    if ((!welcome && (!isHtml || response.status < 200 || response.status >= 300)) || isFramingBlocked(response.headers)) {
      this.frame = null;
      this.token = "";
      this.currentPath = normalized;
      const rendered = renderGuestResponse(this.container, response, { title: this.title });
      return { ...rendered, status: response.status, path: normalized };
    }
    const html = welcome ? `<!doctype html><html lang="en"><head><title>nxa guest preview</title>
      <style>body{margin:0;min-height:100vh;display:grid;place-items:center;background:#050706;
      color:#d7f5e2;font:14px/1.6 monospace}main{padding:2rem}h1{font-size:1.1rem;color:#7fffb0}
      code{color:#ffd166;overflow-wrap:anywhere}</style></head><body>
      <main><h1>nxa guest preview is ready</h1>
      Write your static site to <code>/workspace/site/index.html</code> and reload this Preview tab.
      </main></body></html>` : decodeText(response.body, response.headers);
    const token = randomToken();
    const assets = new PreviewAssets({ pool: this.pool, port: this.port, signal: controller.signal });
    const transformed = await transformHtml(html, {
      port: this.port,
      path: normalized,
      assets,
      token,
    });
    if (this.disposed || generation !== this.generation) {
      throw abortError("guest preview was superseded");
    }
    const iframe = document.createElement("iframe");
    iframe.className = "vm-browser-frame";
    iframe.title = this.title;
    iframe.setAttribute("sandbox", "allow-scripts allow-forms");
    iframe.setAttribute("referrerpolicy", "no-referrer");
    iframe.srcdoc = transformed.html;
    this.frame = iframe;
    this.token = token;
    this.visualsPaused = false;
    this.currentPath = normalized;
    iframe.addEventListener("load", () => this.#verifyFrame(iframe, generation, token));
    this.container.replaceChildren(iframe);
    return {
      rendered: true,
      blocked: false,
      status: response.status,
      path: normalized,
      assets: transformed.assets,
    };
  }

  #verifyFrame(frame, generation, token) {
    if (
      this.disposed
      || this.frame !== frame
      || this.token !== token
      || generation !== this.generation
    ) return;
    clearTimeout(this.loadCheck?.timer);
    const timer = setTimeout(() => {
      if (
        this.disposed
        || this.frame !== frame
        || this.token !== token
        || generation !== this.generation
      ) return;
      this.loadCheck = null;
      this.#blockGuestNavigation();
    }, PREVIEW_LOAD_CHECK_MS);
    this.loadCheck = { frame, token, timer };
    try {
      frame.contentWindow?.postMessage({ __nxaPreview: true, token, type: "ping" }, "*");
    } catch {
      // The timeout replaces a frame that no longer runs the preview runtime.
    }
  }

  #blockGuestNavigation() {
    const frame = this.frame;
    this.frame = null;
    this.token = "";
    this.generation += 1;
    this.loadAbort?.abort();
    this.loadAbort = null;
    this.#cancelRuntime();
    frame?.remove();
    renderGuestResponse(this.container, {
      status: 403,
      headers: { "content-type": "text/plain; charset=utf-8" },
      body: "Preview blocked navigation outside the guest port.",
    }, { title: this.title });
  }

  async #submitForm(message) {
    const path = resolvePreviewPath(this.port, typeof message.path === "string" ? message.path : "", "/");
    if (!path) return;
    let headers;
    try {
      headers = sanitizeRuntimeHeaders(message.headers ?? {});
    } catch {
      return;
    }
    let body = new Uint8Array(0);
    if (message.body !== undefined && message.body !== null) {
      if (!(message.body instanceof ArrayBuffer) || message.body.byteLength > PREVIEW_LIMITS.MAX_REQUEST_BYTES) {
        return;
      }
      body = new Uint8Array(message.body);
    }
    if (this.disposed) return;
    const generation = ++this.generation;
    this.loadAbort?.abort();
    this.#cancelRuntime();
    this.watchingLayout = false;
    this.token = "";
    const controller = new AbortController();
    this.loadAbort = controller;
    const requestHeaders = {
      accept: "text/html,application/xhtml+xml,text/plain;q=0.9,*/*;q=0.8",
      ...headers,
    };
    try {
      let method = "POST";
      let target = path;
      for (let hop = 0; hop < 4; hop += 1) {
        const response = await this.pool.run(
          {
            port: this.port,
            method,
            path: target,
            headers: requestHeaders,
            body: body.byteLength > 0 ? body : undefined,
          },
          { signal: controller.signal, timeoutMs: PREVIEW_LIMITS.LOAD_TIMEOUT_MS },
        );
        if (this.disposed || generation !== this.generation) return;
        const redirects = [301, 302, 303, 307, 308];
        const location = redirects.includes(response.status)
          ? header(response.headers, "location")
          : "";
        const next = location ? resolvePreviewPath(this.port, location, target) : null;
        if (next) {
          if (response.status === 307 || response.status === 308) {
            target = next;
            continue;
          }
          method = "GET";
          delete requestHeaders["content-type"];
          body = new Uint8Array(0);
          target = next;
          continue;
        }
        await this.#renderResponse(response, target, generation, controller);
        if (!this.disposed && generation === this.generation) {
          this.onNavigate?.(target, { rendered: true });
        }
        return;
      }
      throw new Error("Too many form redirects");
    } catch (error) {
      if (this.disposed || generation !== this.generation || error?.name === "AbortError") return;
      this.frame = null;
      this.token = "";
      this.currentPath = path;
      renderGuestResponse(this.container, {
        status: 502,
        headers: { "content-type": "text/plain; charset=utf-8" },
        body: `Form submission failed: ${error instanceof Error ? error.message : String(error)}`,
      }, { title: this.title });
    }
  }

  #cancelRuntime() {
    clearTimeout(this.loadCheck?.timer);
    this.loadCheck = null;
    this.clearVisuals();
    for (const controller of this.runtime.values()) {
      try {
        controller.abort();
      } catch {}
    }
    this.runtime.clear();
  }

  pauseVisuals() {
    this.visualsPaused = true;
    this.clearVisuals();
    this.frame?.contentWindow?.postMessage?.({ type: "nxa-preview-hidden" }, "*");
  }

  clearVisuals() {
    clearTimeout(this.themeTimer);
    this.themeTimer = null;
    this.pendingTheme = null;
    this.clearSite();
    this.onTheme?.(null);
    this.effects?.reset();
  }

  clearSite() {
    clearTimeout(this.siteTimer);
    this.siteTimer = null;
    this.pendingSite = null;
    this.onSite?.(null);
  }

  updateSiteLayout(layout) {
    this.siteLayout = layout;
    this.effects?.updateLayout(layout);
    this.#sendSiteLayout();
  }

  #sendSiteLayout() {
    if (!this.watchingLayout || !this.siteLayout || !this.token) return;
    this.frame?.contentWindow?.postMessage({
      __nxaPreview: true, token: this.token, type: "site-layout", layout: this.siteLayout,
    }, "*");
  }

  #handleMessage(event) {
    if (this.disposed || !this.frame || event.source !== this.frame.contentWindow) return;
    const message = event.data;
    if (!message || typeof message !== "object" || message.__nxaPreview !== true) return;
    if (!this.token || message.token !== this.token) return;
    if (message.type === "pong") {
      if (this.loadCheck?.token === this.token) {
        clearTimeout(this.loadCheck.timer);
        this.loadCheck = null;
      }
      return;
    }
    if (message.type === "effect") {
      if (!this.visualsPaused) this.effects?.handle(message);
      return;
    }
    if (message.type === "site-layout-watch") {
      this.watchingLayout = message.watch === true;
      this.#sendSiteLayout();
      return;
    }
    if (message.type === "site") {
      if (this.visualsPaused || !this.onSite) return;
      if (message.appearance === null) {
        this.clearSite();
        return;
      }
      const appearance = parseSiteAppearance(message.appearance);
      if (!appearance) return;
      this.pendingSite = appearance;
      this.siteTimer ??= setTimeout(() => {
        this.siteTimer = null;
        this.onSite?.(this.pendingSite);
      }, 250);
      return;
    }
    if (message.type === "theme") {
      if (this.visualsPaused || !this.onTheme) return;
      if (message.name === null) {
        this.clearVisuals();
        return;
      }
      const { accent, haze, edge } = message.name ?? {};
      if (![accent, haze, edge].every((color) => typeof color === "string" && /^#[0-9a-f]{6}$/i.test(color))) return;
      // Coalesce bursts in the parent, including requests sent without the helper.
      this.pendingTheme = { accent, haze, edge };
      if (this.themeTimer === null) {
        this.themeTimer = setTimeout(() => {
          this.themeTimer = null;
          this.onTheme?.(this.pendingTheme);
        }, 250);
      }
      return;
    }
    if (message.type === "navigate") {
      if (typeof message.path !== "string") return;
      const normalized = resolvePreviewPath(this.port, message.path, "/");
      if (normalized && typeof this.onNavigate === "function") this.onNavigate(normalized);
      return;
    }
    if (message.type === "submit") {
      void this.#submitForm(message);
      return;
    }
    if (message.type === "abort") {
      const id = typeof message.id === "string" ? message.id : "";
      const controller = this.runtime.get(id);
      if (controller) {
        controller.abort();
        this.runtime.delete(id);
      }
      return;
    }
    if (message.type === "fetch") {
      void this.#handleRuntimeFetch(message);
    }
  }

  async #handleRuntimeFetch(message) {
    const id = typeof message.id === "string" && message.id.length <= 32 ? message.id : "";
    if (!id) return;
    const frame = this.frame;
    const token = this.token;
    const reply = (payload, transfer = []) => {
      if (this.disposed || !frame || this.frame !== frame || this.token !== token) return;
      frame.contentWindow?.postMessage(
        { __nxaPreview: true, token, type: "response", id, ...payload },
        "*",
        transfer,
      );
    };
    const fail = (text) => reply({ ok: false, message: text });
    if (this.runtime.has(id)) {
      fail("duplicate pending guest preview request id");
      return;
    }
    if (this.runtime.size >= PREVIEW_LIMITS.MAX_PENDING_RUNTIME_REQUESTS) {
      fail("too many pending guest preview requests");
      return;
    }
    const request = message.request;
    if (!request || typeof request !== "object" || Array.isArray(request)) {
      fail("invalid guest preview request");
      return;
    }
    const method = typeof request.method === "string" ? request.method.toUpperCase() : "";
    if (!["GET", "HEAD", "POST"].includes(method)) {
      fail("guest preview supports only GET, HEAD, and POST");
      return;
    }
    const path = typeof request.path === "string" ? request.path : "";
    if (
      path.length === 0
      || path.length > PREVIEW_LIMITS.MAX_PATH_BYTES
      || path[0] !== "/"
      || /[\r\n\0 ]/.test(path)
    ) {
      fail("invalid guest preview path");
      return;
    }
    let headers;
    try {
      headers = sanitizeRuntimeHeaders(request.headers);
    } catch (error) {
      fail(error instanceof Error ? error.message : String(error));
      return;
    }
    let body = new Uint8Array(0);
    if (message.body !== undefined && message.body !== null) {
      if (!(message.body instanceof ArrayBuffer)) {
        fail("invalid guest preview request body");
        return;
      }
      body = new Uint8Array(message.body);
      if (body.length > PREVIEW_LIMITS.MAX_REQUEST_BYTES) {
        fail("guest preview request body exceeds 64 KiB");
        return;
      }
    }
    if ((method === "GET" || method === "HEAD") && body.length > 0) {
      fail("GET and HEAD requests cannot have a body");
      return;
    }
    const controller = new AbortController();
    this.runtime.set(id, controller);
    try {
      const result = await this.pool.run(
        {
          port: this.port,
          method,
          path,
          headers,
          body: body.length > 0 ? body : undefined,
        },
        { signal: controller.signal, timeoutMs: PREVIEW_LIMITS.REQUEST_TIMEOUT_MS },
      );
      if (controller.signal.aborted) return;
      const bytes = result.body;
      const transfer = bytes.byteLength > 0 ? [bytes.buffer] : [];
      reply({
        ok: true,
        status: result.status,
        headers: result.headers ?? {},
        body: bytes.byteLength > 0 ? bytes.buffer : new ArrayBuffer(0),
      }, transfer);
    } catch (error) {
      if (controller.signal.aborted) return;
      fail(error instanceof Error ? error.message : String(error));
    } finally {
      if (this.runtime.get(id) === controller) this.runtime.delete(id);
    }
  }
}

function buildRuntimeScript(config) {
  return `(${guestRuntime.toString()})(${escapeScriptText(JSON.stringify(config))});`;
}

// Serialized into the sandboxed preview document. This function must remain
// self-contained: no imports or outer references survive the conversion.
function guestRuntime(config) {
  "use strict";
  // Opaque origins throw even on reading window.localStorage. Keep both
  // stores private to this document, including named property access.
  function memoryStorage() {
    const data = new Map();
    let size = 0;
    const api = {
      get length() { return data.size; },
      key(index) { return Array.from(data.keys())[index >>> 0] ?? null; },
      getItem(key) { return data.get(String(key)) ?? null; },
      setItem(key, value) {
        key = String(key);
        value = String(value);
        const next = size + value.length + (data.has(key) ? -data.get(key).length : key.length);
        if (next > 524288 || (!data.has(key) && data.size >= 4096)) {
          throw new DOMException("Preview storage is full", "QuotaExceededError");
        }
        data.set(key, value);
        size = next;
      },
      removeItem(key) {
        key = String(key);
        if (data.has(key)) size -= key.length + data.get(key).length;
        data.delete(key);
      },
      clear() { data.clear(); size = 0; },
    };
    return new Proxy(Object.create(null), {
      get: (_, key) => key in api ? api[key] : data.get(key),
      set(_, key, value) { api.setItem(key, value); return true; },
      deleteProperty(_, key) { api.removeItem(key); return true; },
      has: (_, key) => key in api || data.has(key),
      ownKeys: () => Array.from(data.keys()),
      getOwnPropertyDescriptor: (_, key) => data.has(key)
        ? { configurable: true, enumerable: true, writable: true, value: data.get(key) }
        : undefined,
    });
  }
  for (const name of ["localStorage", "sessionStorage"]) {
    Object.defineProperty(window, name, { configurable: true, value: memoryStorage() });
  }

  // Render untrusted diagnostics inside the guest, never as website UI.
  let reported = false;
  function reportError(message) {
    if (reported) return;
    reported = true;
    const show = () => {
      const notice = document.createElement("div");
      notice.setAttribute("role", "alert");
      notice.style.cssText = "position:fixed;bottom:0;left:0;right:0;z-index:2147483647;padding:8px;background:#391414;color:#fff;font:13px monospace;overflow-wrap:anywhere";
      notice.textContent = `JavaScript: ${String(message).slice(0, 300)}`;
      notice.onclick = () => notice.remove();
      document.body.appendChild(notice);
    };
    if (document.body) show();
    else document.addEventListener("DOMContentLoaded", show, { once: true });
  }
  window.addEventListener("error", (event) => reportError(event.message));
  window.addEventListener("unhandledrejection", (event) => reportError(event.reason));
  if (config.scriptError) reportError(config.scriptError);

  const origin = `http://127.0.0.1:${config.port}`;
  const previewBaseOrigin = typeof config.baseOrigin === "string" ? config.baseOrigin : "";
  const hostOrigin = typeof config.hostOrigin === "string" && config.hostOrigin
    ? config.hostOrigin
    : null;
  const token = config.token;
  let baseHref = new URL(config.path || "/", origin).href;
  let nextId = 1;
  const pending = new Map();
  const allowedMethods = { GET: true, HEAD: true, POST: true };

  function makeAbortError() {
    try {
      return new DOMException("The operation was aborted.", "AbortError");
    } catch {
      const error = new Error("The operation was aborted.");
      error.name = "AbortError";
      return error;
    }
  }

  function post(message, transfer) {
    window.parent.postMessage(
      Object.assign({ __nxaPreview: true, token }, message),
      "*",
      transfer || [],
    );
  }

  function visualLayer(name) {
    return {
      set({ css = "", js = "", blend = "screen" }) {
        if (typeof js === "function") js = `(${js.toString()})();`;
        post({ type: "effect", name, action: "set", css, js, blend });
      },
      emit: (value) => post({ type: "effect", name, action: "emit", value }),
      clear: () => post({ type: "effect", name, action: "clear" }),
    };
  }

  const layoutListeners = new Set();
  let lastLayout = null;
  window.nxa = {
    theme: { set: (name) => post({ type: "theme", name }) },
    background: visualLayer("background"),
    effects: visualLayer("effects"),
    site: {
      set: (appearance) => post({ type: "site", appearance }),
      clear: () => post({ type: "site", appearance: null }),
      onLayout(listener) {
        if (typeof listener !== "function") throw new TypeError("A layout listener is required");
        if (!layoutListeners.size) post({ type: "site-layout-watch", watch: true });
        layoutListeners.add(listener);
        if (lastLayout) listener(lastLayout);
        return () => {
          layoutListeners.delete(listener);
          if (!layoutListeners.size) {
            lastLayout = null;
            post({ type: "site-layout-watch", watch: false });
          }
        };
      },
    },
    reset: () => post({ type: "theme", name: null }),
  };

  window.addEventListener("message", (event) => {
    if (event.source !== window.parent) return;
    const message = event.data;
    if (
      !message
      || message.__nxaPreview !== true
      || message.token !== token
    ) return;
    if (message.type === "ping") {
      post({ type: "pong" });
      return;
    }
    if (message.type === "site-layout") {
      lastLayout = message.layout;
      for (const listener of layoutListeners) listener(lastLayout);
      return;
    }
    if (message.type !== "response") return;
    const entry = pending.get(message.id);
    if (!entry) return;
    pending.delete(message.id);
    if (entry.onAbort && entry.signal) entry.signal.removeEventListener("abort", entry.onAbort);
    if (message.ok) entry.resolve(message);
    else entry.reject(new Error(message.message || "guest preview request failed"));
  });

  function resolveUrl(reference, base) {
    let url;
    try {
      url = new URL(String(reference), base || baseHref);
    } catch {
      return null;
    }
    if (url.protocol === "http:" && url.origin === origin) return url;
    // URL/Request objects resolved against the preview document's synthetic
    // base or the host document's base URL still address guest port paths.
    if (
      url.protocol === "http:"
      && ((previewBaseOrigin && url.origin === previewBaseOrigin)
        || (hostOrigin && url.origin === hostOrigin))
    ) {
      try {
        return new URL(`${origin}${url.pathname}${url.search}${url.hash}`);
      } catch {
        return null;
      }
    }
    return null;
  }

  function resolvePath(reference) {
    const url = resolveUrl(reference);
    return url ? `${url.pathname}${url.search}` : null;
  }

  function headersToObject(headers) {
    const result = {};
    if (!headers) return result;
    let entries;
    if (typeof Headers !== "undefined" && headers instanceof Headers) entries = headers.entries();
    else if (Array.isArray(headers)) entries = headers;
    else if (typeof headers[Symbol.iterator] === "function") entries = headers;
    else entries = Object.entries(headers);
    for (const pair of entries) {
      const name = String(pair[0]).toLowerCase();
      const value = String(pair[1]);
      if (!name) continue;
      result[name] = result[name] === undefined ? value : `${result[name]}, ${value}`;
    }
    return result;
  }

  function formParams(data) {
    const params = new URLSearchParams();
    for (const [name, value] of data) {
      if (typeof value !== "string") {
        throw new TypeError("File fields are unsupported in Preview. Send the file as the fetch body.");
      }
      params.append(name, value);
    }
    return params;
  }

  async function encodeBody(body) {
    if (body === null || body === undefined) return { bytes: null, contentType: null };
    if (typeof body === "string") {
      return {
        bytes: new TextEncoder().encode(body),
        contentType: "text/plain;charset=UTF-8",
      };
    }
    if (typeof URLSearchParams !== "undefined" && body instanceof URLSearchParams) {
      return {
        bytes: new TextEncoder().encode(body.toString()),
        contentType: "application/x-www-form-urlencoded;charset=UTF-8",
      };
    }
    if (body instanceof ArrayBuffer) return { bytes: new Uint8Array(body.slice(0)), contentType: null };
    if (ArrayBuffer.isView(body)) {
      return {
        bytes: new Uint8Array(body.buffer.slice(body.byteOffset, body.byteOffset + body.byteLength)),
        contentType: null,
      };
    }
    if (typeof Blob !== "undefined" && body instanceof Blob) {
      return {
        bytes: new Uint8Array(await body.arrayBuffer()),
        contentType: body.type || null,
      };
    }
    if (typeof FormData !== "undefined" && body instanceof FormData) {
      const params = formParams(body);
      return {
        bytes: new TextEncoder().encode(params.toString()),
        contentType: "application/x-www-form-urlencoded;charset=UTF-8",
      };
    }
    throw new TypeError("Unsupported request body type in guest preview");
  }

  function sendRequest(request, signal) {
    return new Promise((resolve, reject) => {
      if (signal && signal.aborted) {
        reject(makeAbortError());
        return;
      }
      const id = String(nextId++);
      const entry = { resolve, reject, signal: signal || null, onAbort: null };
      entry.onAbort = () => {
        pending.delete(id);
        if (signal) signal.removeEventListener("abort", entry.onAbort);
        post({ type: "abort", id });
        reject(makeAbortError());
      };
      if (signal) signal.addEventListener("abort", entry.onAbort, { once: true });
      pending.set(id, entry);
      let bodyBytes = null;
      if (request.body) {
        bodyBytes = request.body.slice();
      }
      const payload = {
        type: "fetch",
        id,
        request: {
          method: request.method,
          path: request.path,
          headers: request.headers || {},
        },
      };
      const transfer = [];
      if (bodyBytes && bodyBytes.byteLength > 0) {
        payload.body = bodyBytes.buffer;
        transfer.push(bodyBytes.buffer);
      }
      try {
        post(payload, transfer);
      } catch (error) {
        pending.delete(id);
        if (signal) signal.removeEventListener("abort", entry.onAbort);
        reject(error);
      }
    });
  }

  window.fetch = async function guestFetch(input, init = {}) {
    const requestInput = typeof Request !== "undefined" && input instanceof Request ? input : null;
    const url = requestInput ? requestInput.url : String(input);
    const method = String(
      (init && init.method) || (requestInput && requestInput.method) || "GET",
    ).toUpperCase();
    if (!allowedMethods[method]) {
      throw new TypeError("Guest preview supports only GET, HEAD, and POST requests.");
    }
    const path = resolvePath(url);
    if (!path) throw new TypeError("Guest preview cannot reach that URL.");
    const headers = requestInput ? headersToObject(requestInput.headers) : {};
    if (init && init.headers !== undefined) {
      Object.assign(headers, headersToObject(init.headers));
    }
    const signal = (init && init.signal) || (requestInput && requestInput.signal) || null;
    if (method === "GET" || method === "HEAD") {
      if (init && init.body !== undefined && init.body !== null) {
        throw new TypeError("Request with GET/HEAD method cannot have body.");
      }
      if (requestInput && requestInput.body !== null) {
        throw new TypeError("Request with GET/HEAD method cannot have body.");
      }
    }
    let body = null;
    if (init && init.body !== undefined && init.body !== null) {
      body = await encodeBody(init.body);
      if (body.contentType && !headers["content-type"]) headers["content-type"] = body.contentType;
    } else if (requestInput && requestInput.body !== null) {
      const buffer = await requestInput.clone().arrayBuffer();
      if (buffer.byteLength > 0) body = { bytes: new Uint8Array(buffer), contentType: null };
    }
    if (body && body.bytes && body.bytes.byteLength > 64 * 1024) {
      throw new TypeError("Guest preview request body exceeds 64 KiB.");
    }
    const result = await sendRequest({
      method,
      path,
      headers,
      body: body && body.bytes ? body.bytes : null,
    }, signal);
    const responseHeaders = new Headers();
    for (const [name, value] of Object.entries(result.headers || {})) {
      try {
        responseHeaders.set(name, String(value));
      } catch {}
    }
    const status = Number.isInteger(result.status) ? result.status : 502;
    const noBody = method === "HEAD" || status === 204 || status === 205 || status === 304;
    const bytes = result.body ? new Uint8Array(result.body) : new Uint8Array(0);
    return new Response(noBody ? null : bytes, { status, headers: responseHeaders });
  };

  class GuestXMLHttpRequest extends EventTarget {
    constructor() {
      super();
      this.readyState = 0;
      this.status = 0;
      this.statusText = "";
      this.response = null;
      this.responseText = "";
      this.responseType = "";
      this.responseURL = "";
      this.withCredentials = false;
      this.onreadystatechange = null;
      this.onload = null;
      this.onerror = null;
      this.onabort = null;
      this.onloadend = null;
      this._method = "";
      this._url = "";
      this._async = true;
      this._headers = {};
      this._responseHeaders = {};
      this._sendFlag = false;
      this._controller = null;
    }

    _dispatch(type) {
      const event = new Event(type);
      const handler = this[`on${type}`];
      if (typeof handler === "function") {
        try {
          handler.call(this, event);
        } catch (error) {
          setTimeout(() => {
            throw error;
          }, 0);
        }
      }
      this.dispatchEvent(event);
    }

    open(method, url, async) {
      if (arguments.length < 2) throw new TypeError("Not enough arguments to XMLHttpRequest.open.");
      this._method = String(method).toUpperCase();
      this._url = String(url);
      this._async = async === undefined ? true : Boolean(async);
      this._headers = {};
      this._responseHeaders = {};
      this.status = 0;
      this.statusText = "";
      this.response = null;
      this.responseText = "";
      this.responseURL = "";
      this.readyState = 1;
      this._dispatch("readystatechange");
    }

    setRequestHeader(name, value) {
      if (this.readyState !== 1 || this._sendFlag) {
        throw new DOMException("XMLHttpRequest is not opened.", "InvalidStateError");
      }
      const key = String(name).toLowerCase();
      if (!/^[!#$%&'*+.^_`|~0-9a-z-]+$/.test(key)) {
        throw new DOMException("Invalid header name.", "SyntaxError");
      }
      const text = String(value);
      this._headers[key] = this._headers[key] === undefined ? text : `${this._headers[key]}, ${text}`;
    }

    send(body) {
      if (this.readyState !== 1 || this._sendFlag) {
        throw new DOMException("XMLHttpRequest is not opened.", "InvalidStateError");
      }
      if (!this._async) {
        throw new DOMException("Synchronous XMLHttpRequest is not supported in guest preview.", "NotSupportedError");
      }
      if (!allowedMethods[this._method]) {
        this._sendFlag = true;
        queueMicrotask(() => this._networkError());
        return;
      }
      const path = resolvePath(this._url);
      if (!path) {
        this._sendFlag = true;
        queueMicrotask(() => this._networkError());
        return;
      }
      this._sendFlag = true;
      this._responseURL = `${origin}${path}`;
      this.responseURL = this._responseURL;
      this._controller = new AbortController();
      const controller = this._controller;
      let payloadBody = null;
      if (this._method !== "GET" && this._method !== "HEAD" && body !== undefined && body !== null) {
        if (body instanceof Document) {
          payloadBody = { bytes: new TextEncoder().encode(new XMLSerializer().serializeToString(body)), contentType: "text/xml" };
        } else if (typeof body === "string" || body instanceof URLSearchParams || body instanceof Blob
          || body instanceof ArrayBuffer || ArrayBuffer.isView(body)) {
          payloadBody = body;
        } else {
          payloadBody = String(body);
        }
      }
      (async () => {
        try {
          let bytes = null;
          if (payloadBody !== null) {
            const encoded = await encodeBody(payloadBody);
            bytes = encoded.bytes;
            if (encoded.contentType && !this._headers["content-type"]) {
              this._headers["content-type"] = encoded.contentType;
            }
          }
          const result = await sendRequest({
            method: this._method,
            path,
            headers: this._headers,
            body: bytes,
          }, controller.signal);
          if (controller.signal.aborted) return;
          this.status = Number.isInteger(result.status) ? result.status : 502;
          this._responseHeaders = {};
          for (const [name, value] of Object.entries(result.headers || {})) {
            this._responseHeaders[String(name).toLowerCase()] = String(value);
          }
          this.readyState = 2;
          this._dispatch("readystatechange");
          this.readyState = 3;
          this._dispatch("readystatechange");
          const responseBytes = result.body ? new Uint8Array(result.body) : new Uint8Array(0);
          const contentType = this.getResponseHeader("content-type") || "";
          if (this.responseType === "arraybuffer") {
            this.response = responseBytes.buffer;
          } else if (this.responseType === "blob") {
            this.response = new Blob([responseBytes], { type: contentType });
          } else if (this.responseType === "json") {
            try {
              this.response = JSON.parse(new TextDecoder().decode(responseBytes));
            } catch {
              this.response = null;
            }
          } else if (this.responseType === "document") {
            this.response = null;
          } else {
            const text = new TextDecoder().decode(responseBytes);
            this.responseText = text;
            this.response = text;
          }
          this.readyState = 4;
          this._sendFlag = false;
          this._dispatch("readystatechange");
          this._dispatch("load");
          this._dispatch("loadend");
        } catch {
          if (controller.signal.aborted) return;
          this._networkError();
        }
      })();
    }

    _networkError() {
      this.status = 0;
      this.statusText = "";
      this.response = null;
      this.responseText = "";
      this.readyState = 4;
      this._sendFlag = false;
      this._dispatch("readystatechange");
      this._dispatch("error");
      this._dispatch("loadend");
    }

    abort() {
      const controller = this._controller;
      this._controller = null;
      if (controller) controller.abort();
      if (this._sendFlag) {
        this._sendFlag = false;
        this.readyState = 4;
        this._dispatch("readystatechange");
        this._dispatch("abort");
        this._dispatch("loadend");
        this.readyState = 0;
      }
    }

    getResponseHeader(name) {
      if (this.readyState < 2) return null;
      const value = this._responseHeaders[String(name).toLowerCase()];
      return value === undefined ? null : value;
    }

    getAllResponseHeaders() {
      if (this.readyState < 2) return "";
      return Object.entries(this._responseHeaders)
        .map(([name, value]) => `${name}: ${value}\r\n`)
        .join("");
    }
  }
  GuestXMLHttpRequest.UNSENT = 0;
  GuestXMLHttpRequest.OPENED = 1;
  GuestXMLHttpRequest.HEADERS_RECEIVED = 2;
  GuestXMLHttpRequest.LOADING = 3;
  GuestXMLHttpRequest.DONE = 4;
  window.XMLHttpRequest = GuestXMLHttpRequest;

  window.addEventListener("click", (event) => {
    if (event.defaultPrevented || event.button !== 0
      || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    const path = typeof event.composedPath === "function" ? event.composedPath() : [];
    let anchor = null;
    for (const node of path) {
      if (node && typeof node.matches === "function" && node.matches("a[href]")) {
        anchor = node;
        break;
      }
    }
    if (!anchor) {
      const target = event.target;
      anchor = target && typeof target.closest === "function" ? target.closest("a[href]") : null;
    }
    if (!anchor) return;
    if (anchor.target && anchor.target.toLowerCase() !== "_self") {
      event.preventDefault();
      return;
    }
    const href = anchor.getAttribute("href");
    if (!href || href.startsWith("#")) return;
    let url;
    try {
      url = new URL(href, baseHref);
    } catch {
      event.preventDefault();
      return;
    }
    if (url.protocol !== "http:" || url.origin !== origin) {
      event.preventDefault();
      return;
    }
    event.preventDefault();
    post({ type: "navigate", path: `${url.pathname}${url.search}` });
  }, true);

  function submitForm(form, submitter = null, event = null) {
    const method = (submitter?.getAttribute("formmethod") ?? form.getAttribute("method") ?? "GET").toUpperCase();
    if (method === "DIALOG") return;
    event?.preventDefault();
    const action = (submitter?.getAttribute("formaction") ?? form.getAttribute("action")) || baseHref;
    let url;
    try {
      url = new URL(action, baseHref);
    } catch {
      return;
    }
    if (url.protocol !== "http:" || url.origin !== origin) return;
    let params;
    try {
      params = formParams(new FormData(form, submitter));
    } catch (error) {
      reportError(error.message);
      return;
    }
    if (method === "POST") {
      const body = new TextEncoder().encode(params.toString());
      if (body.byteLength > 64 * 1024) {
        reportError("Form submission exceeds 64 KiB.");
        return;
      }
      post({
        type: "submit",
        path: `${url.pathname}${url.search}`,
        headers: { "content-type": "application/x-www-form-urlencoded;charset=UTF-8" },
        body: body.buffer,
      }, [body.buffer]);
      return;
    }
    if (method !== "GET") return;
    const query = params.toString();
    const search = [url.search.replace(/^\?/, ""), query].filter(Boolean).join("&");
    post({ type: "navigate", path: `${url.pathname}${search ? `?${search}` : ""}` });
  }

  window.addEventListener("submit", (event) => {
    const form = event.target;
    if (typeof HTMLFormElement === "undefined" || !(form instanceof HTMLFormElement)) return;
    if (event.defaultPrevented) return;
    submitForm(form, event.submitter, event);
  });

  if (typeof HTMLFormElement !== "undefined") {
    HTMLFormElement.prototype.submit = function submit() {
      submitForm(this);
    };
  }

  window.history.pushState = function pushState(_state, _title, url) {
    if (url === undefined || url === null) return;
    const next = resolveUrl(url);
    if (!next) throw new DOMException("Guest preview cannot navigate to that URL.", "SecurityError");
    baseHref = next.href;
  };
  window.history.replaceState = function replaceState(_state, _title, url) {
    if (url === undefined || url === null) return;
    const next = resolveUrl(url);
    if (!next) throw new DOMException("Guest preview cannot navigate to that URL.", "SecurityError");
    baseHref = next.href;
  };
}
