import test from "node:test";
import assert from "node:assert/strict";
import {
  GuestPreviewSession,
  GuestRequestPool,
  PREVIEW_BASE_ORIGIN,
  PREVIEW_CSP,
  PREVIEW_LIMITS,
  PreviewAssets,
  processCss,
} from "../preview.js";
import { parseSiteAppearance } from "../preview-site.js";

function streamResponse(status, contentType, body) {
  const bytes = typeof body === "string" ? new TextEncoder().encode(body) : body;
  let sent = false;
  return {
    status,
    headers: { "content-type": contentType },
    async read() {
      if (sent) return null;
      sent = true;
      return bytes;
    },
    async cancel() {},
  };
}

function poolWith(routes, requests) {
  return {
    async run(request) {
      requests.push(request);
      const route = routes[request.path];
      if (!route) {
        return {
          status: 404,
          headers: { "content-type": "text/plain" },
          body: new TextEncoder().encode("not found"),
        };
      }
      const body = route.body ?? new Uint8Array(0);
      return {
        status: route.status ?? 200,
        headers: { "content-type": route.contentType ?? "application/octet-stream" },
        body: typeof body === "string" ? new TextEncoder().encode(body) : body,
      };
    },
  };
}

test("preview documents resolve relative URLs against a synthetic invalid base, never the outer site", () => {
  assert.equal(new URL(PREVIEW_BASE_ORIGIN).hostname.endsWith(".invalid"), true);
  assert.ok(PREVIEW_CSP.includes(`base-uri ${PREVIEW_BASE_ORIGIN}`));
  assert.equal(PREVIEW_CSP.includes("base-uri 'none'"), false);
});

test("PreviewAssets bounds repeated inline references by cumulative bytes", async () => {
  const requests = [];
  const body = new Uint8Array(700 * 1024).fill(65);
  const assets = new PreviewAssets({
    pool: poolWith({ "/image.png": { contentType: "image/png", body } }, requests),
    port: 8000,
  });
  let accepted = 0;
  let rejected = null;
  for (let attempt = 0; attempt < PREVIEW_LIMITS.MAX_INLINE_REFERENCES; attempt += 1) {
    try {
      const url = await assets.loadDataUrl("/image.png");
      assert.match(url, /^data:image\/png;base64,/);
      accepted += 1;
    } catch (error) {
      rejected = error;
      break;
    }
  }
  assert.ok(accepted > 0);
  assert.match(rejected?.message ?? "", /inline size limit/);
  assert.ok(assets.inlineBytes <= PREVIEW_LIMITS.MAX_INLINE_BYTES);
  assert.equal(requests.length, 1);
});

test("PreviewAssets bounds inline reference count for cached small assets", async () => {
  const requests = [];
  const assets = new PreviewAssets({
    pool: poolWith({
      "/tiny.png": { contentType: "image/png", body: new Uint8Array([1, 2, 3]) },
    }, requests),
    port: 8000,
  });
  for (let attempt = 0; attempt < PREVIEW_LIMITS.MAX_INLINE_REFERENCES; attempt += 1) {
    await assets.loadDataUrl("/tiny.png");
  }
  assert.equal(requests.length, 1);
  await assert.rejects(
    () => assets.loadDataUrl("/tiny.png"),
    /inline reference limit/,
  );
  assert.equal(requests.length, 1);
});

test("concurrent inline references encode an asset once and skip encoding over budget", async (t) => {
  const requests = [];
  const body = new Uint8Array(1024 * 1024);
  const assets = new PreviewAssets({
    pool: poolWith({ "/a.png": { body }, "/b.png": { body } }, requests),
    port: 8000,
  });
  const encode = t.mock.method(globalThis, "btoa");
  const results = await Promise.all(Array.from({ length: 8 }, () => assets.loadDataUrl("/a.png")));
  assert.ok(results.every((result) => result === results[0]));
  assert.equal(requests.length, 1);
  assert.equal(encode.mock.callCount(), 1);

  await assert.rejects(assets.loadDataUrl("/b.png"), /inline size limit/);
  assert.equal(encode.mock.callCount(), 1);
});

test("processCss skips cyclic imports", async () => {
  const requests = [];
  const assets = new PreviewAssets({
    pool: poolWith({
      "/a.css": { contentType: "text/css", body: "@import 'b.css';" },
      "/b.css": {
        contentType: "text/css",
        body: "@import 'a.css';\n.b { color: red; }\n",
      },
    }, requests),
    port: 8000,
  });
  const processed = await processCss("@import 'b.css';", "/a.css", assets, 0, true);
  assert.deepEqual(requests.map((request) => request.path), ["/b.css"]);
  assert.match(processed, /\.b \{ color: red; \}/);
  assert.doesNotMatch(processed, /@import/);
});

test("processCss skips expanding imports when the source exceeds the remaining budget", async () => {
  const requests = [];
  const assets = new PreviewAssets({
    pool: poolWith({
      "/fill.css": { body: " ".repeat(1024 * 1024) },
      "/parent.css": { body: "@import 'child.css';" },
      "/child.css": { body: "body { color: red; }" },
    }, requests),
    port: 8000,
  });
  for (let bytes = 0; bytes < PREVIEW_LIMITS.MAX_INLINE_BYTES; bytes += 1024 * 1024) {
    await assets.loadText("/fill.css");
  }
  const processed = await processCss("@import 'parent.css';", "/", assets, 0, true);
  assert.equal(processed, "");
  assert.deepEqual(requests.map(({ path }) => path), ["/fill.css", "/parent.css"]);
});

test("GuestRequestPool releases a timed-out slot and cancels a late stream", { timeout: 1000 }, async (t) => {
  let openLateStream;
  let openNextStream;
  const pool = new GuestRequestPool({
    openStream({ path }) {
      return new Promise((resolve) => {
        if (path === "/slow") openLateStream = resolve;
        else openNextStream = resolve;
      });
    },
  }, 1);
  t.after(() => pool.dispose());
  const slow = pool.run({ path: "/slow" }, { timeoutMs: 10 });
  const next = pool.run({ path: "/next" });
  void next.catch(() => {});
  await assert.rejects(slow, /timed out/);
  assert.equal(typeof openNextStream, "function");

  let cancelled = false;
  openLateStream({ async cancel() { cancelled = true; } });
  await Promise.resolve();
  assert.equal(cancelled, true);
  assert.equal(pool.active, 1);

  openNextStream(streamResponse(200, "text/plain", "ok"));
  assert.equal(new TextDecoder().decode((await next).body), "ok");
  assert.equal(pool.active, 0);
});

test("GuestRequestPool bounds its queue and times out requests before starting them", { timeout: 1000 }, async (t) => {
  const started = [];
  const pool = new GuestRequestPool({
    openStream({ path }) {
      started.push(path);
      return new Promise(() => {});
    },
  }, 1);
  t.after(() => pool.dispose());
  const active = assert.rejects(pool.run({ path: "/active" }), /closed/);
  const queued = Array.from({ length: PREVIEW_LIMITS.MAX_QUEUED_REQUESTS }, () =>
    assert.rejects(pool.run({ path: "/queued" }, { timeoutMs: 10 }), /timed out/));

  await assert.rejects(pool.run({ path: "/overflow" }), /queue is full/);
  await Promise.all(queued);
  assert.deepEqual(started, ["/active"]);
  assert.equal(pool.queue.length, 0);
  pool.dispose();
  await active;
});

test("preview visuals require the current frame and token, validate colors and respect host pause", async (t) => {
  const previousWindow = globalThis.window;
  globalThis.window = { addEventListener() {}, removeEventListener() {} };
  const session = new GuestPreviewSession({ client: {}, container: { replaceChildren() {} }, port: 8000 });
  t.after(() => {
    session.dispose();
    if (previousWindow === undefined) delete globalThis.window;
    else globalThis.window = previousWindow;
  });
  const hidden = [];
  const frame = { postMessage(message) { hidden.push(message); } };
  session.frame = { contentWindow: frame, remove() {} };
  session.token = "current";
  const send = (name, source = frame, token = "current") => session.onMessage({
    source, data: { __nxaPreview: true, type: "theme", name, token },
  });
  const changes = [];
  session.onTheme = (name) => changes.push(name);
  const palette = { accent: "#ffaacc", haze: "#123456", edge: "#abcdef" };
  const other = { ...palette, accent: "#000000" };
  send(other);
  send(palette);
  send(other, {});
  send(other, frame, "old");
  send({ ...palette, haze: "url(external)" });
  await new Promise((resolve) => setTimeout(resolve, 300));
  assert.deepEqual(changes, [palette]);
  const effects = [];
  session.effects = { handle: ({ name }) => effects.push(name), reset: () => effects.push("reset") };
  const effect = (name, source = frame, token = "current") => session.onMessage({
    source, data: { __nxaPreview: true, type: "effect", name, token },
  });
  effect("background", {});
  effect("background", frame, "stale");
  effect("effects");
  send(other);
  session.pauseVisuals();
  send(palette);
  effect("background");
  assert.deepEqual(effects, ["effects", "reset"]);
  assert.deepEqual(hidden, [{ type: "nxa-preview-hidden" }]);
  await new Promise((resolve) => setTimeout(resolve, 300));
  assert.deepEqual(changes, [palette, null]);
});

test("site appearance rejects unknown controls, unsafe values and invalid reorderings atomically", () => {
  const edit = {
    theme: { background: "#071022", radius: 8 },
    layout: { order: ["workspace", "hero"], width: "full", hide: ["hero.media"] },
    text: { "workspace.title": "Winter terminal", "workspace.before": "<snow>" },
  };
  assert.deepEqual(parseSiteAppearance(edit), edit);
  for (const invalid of [
    { layout: { hide: ["workspace.toolbar"] } },
    { layout: { order: ["workspace", "workspace"] } },
    { theme: { background: "url(https://example.com/image)" } },
    { theme: { radius: 999 } },
    { text: { "workspace.before": "x".repeat(281) } },
    { text: { "workspace.title": "\u0000" } },
    { text: { "nav": "Replace navigation" } },
  ]) assert.equal(parseSiteAppearance({ ...edit, ...invalid }), null);
});

test("site edits and geometry belong to the active preview and pause clears pending changes", async (t) => {
  const previousWindow = globalThis.window;
  globalThis.window = { addEventListener() {}, removeEventListener() {} };
  const session = new GuestPreviewSession({ client: {}, container: { replaceChildren() {} }, port: 8000 });
  t.after(() => {
    session.dispose();
    if (previousWindow === undefined) delete globalThis.window;
    else globalThis.window = previousWindow;
  });

  const posted = [];
  const frame = { postMessage: (message) => posted.push(message) };
  session.frame = { contentWindow: frame, remove() {} };
  session.token = "current";
  const send = (message, source = frame, token = "current") => session.onMessage({
    source, data: { __nxaPreview: true, token, ...message },
  });
  const edits = [];
  session.onSite = (edit) => edits.push(edit);
  const layout = { viewport: { width: 1280, height: 720 }, regions: {}, fullscreen: false };
  session.updateSiteLayout(layout);
  send({ type: "site-layout-watch", watch: true }, {});
  send({ type: "site-layout-watch", watch: true }, frame, "stale");
  assert.deepEqual(posted, []);
  send({ type: "site-layout-watch", watch: true });
  assert.deepEqual(posted, [{ __nxaPreview: true, token: "current", type: "site-layout", layout }]);
  send({ type: "site-layout-watch", watch: false });
  session.updateSiteLayout({ ...layout, fullscreen: true });
  assert.equal(posted.length, 1);

  send({ type: "site", appearance: { theme: { accent: "#aaccee" } } });
  send({ type: "site", appearance: { layout: { width: "wide" } } });
  send({ type: "site", appearance: { layout: { width: "full" } } }, frame, "stale");
  await new Promise((resolve) => setTimeout(resolve, 280));
  assert.deepEqual(edits, [{ theme: {}, layout: { width: "wide" }, text: {} }]);
  send({ type: "site", appearance: { layout: { width: "full" } } });
  session.pauseVisuals();
  send({ type: "site", appearance: { layout: { width: "wide" } } });
  await new Promise((resolve) => setTimeout(resolve, 280));
  assert.deepEqual(edits, [{ theme: {}, layout: { width: "wide" }, text: {} }, null]);
});

test("GuestPreviewSession rejects duplicate pending runtime request ids", async (t) => {
  const previousWindow = globalThis.window;
  let listener = null;
  globalThis.window = {
    addEventListener(type, handler) {
      if (type === "message") listener = handler;
    },
    removeEventListener(type, handler) {
      if (type === "message" && listener === handler) listener = null;
    },
  };

  const posted = [];
  const frameWindow = {
    postMessage(message) {
      posted.push(message);
    },
  };
  const frame = {
    contentWindow: frameWindow,
    remove() {},
  };
  const requests = [];
  const client = {
    async openStream(request) {
      requests.push(request);
      return streamResponse(200, "text/plain", new Uint8Array(0));
    },
  };
  const session = new GuestPreviewSession({
    client,
    container: { replaceChildren() {} },
    port: 8000,
  });
  t.after(() => {
    session.dispose();
    if (previousWindow === undefined) delete globalThis.window;
    else globalThis.window = previousWindow;
  });
  session.frame = frame;
  session.token = "test-token";

  const send = () => listener({
    source: frameWindow,
    data: {
      __nxaPreview: true,
      token: "test-token",
      type: "fetch",
      id: "same",
      request: { method: "GET", path: "/item", headers: {} },
    },
  });
  send();
  send();
  assert.equal(requests.length, 1);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(requests.length, 1);
  const duplicate = posted.find((message) => message.id === "same" && message.ok === false);
  assert.ok(duplicate);
  assert.match(duplicate.message, /duplicate/);
});

test("GuestPreviewSession bridges POST forms and follows same-origin redirects", async (t) => {
  const previousWindow = globalThis.window;
  let listener = null;
  globalThis.window = {
    addEventListener(type, handler) {
      if (type === "message") listener = handler;
    },
    removeEventListener(type, handler) {
      if (type === "message" && listener === handler) listener = null;
    },
  };
  const makeNode = () => {
    const node = {
      className: "",
      textContent: "",
      children: [],
      ownerDocument: null,
      append(...children) { this.children.push(...children); },
      replaceChildren(...children) { this.children = children; },
    };
    return node;
  };
  const document = {
    createElement() {
      const node = makeNode();
      node.ownerDocument = document;
      return node;
    },
  };
  const container = makeNode();
  container.ownerDocument = document;
  const requests = [];
  const client = {
    async openStream(request) {
      requests.push({
        method: request.method,
        path: request.path,
        headers: request.headers,
        body: request.body ? new TextDecoder().decode(request.body) : "",
      });
      if (request.path === "/api") return streamResponse(200, "text/plain", "posted");
      if (request.path === "/api-redirect") {
        let sent = false;
        return {
          status: 303,
          headers: { "content-type": "text/html", location: "/done" },
          async read() {
            if (sent) return null;
            sent = true;
            return new Uint8Array(0);
          },
          async cancel() {},
        };
      }
      if (request.path === "/done") return streamResponse(200, "text/plain", "redirected");
      return streamResponse(404, "text/plain", "missing");
    },
  };
  const session = new GuestPreviewSession({ client, container, port: 8000 });
  t.after(() => {
    session.dispose();
    if (previousWindow === undefined) delete globalThis.window;
    else globalThis.window = previousWindow;
  });
  const sendSubmit = (path, token) => {
    const navigation = new Promise((resolve) => {
      session.onNavigate = (path, options) => resolve({ path, ...options });
    });
    const frameWindow = { postMessage() {} };
    session.frame = { contentWindow: frameWindow, remove() {} };
    session.token = token;
    const body = new TextEncoder().encode("name=Ada");
    listener({
      source: frameWindow,
      data: {
        __nxaPreview: true,
        token,
        type: "submit",
        path,
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: body.slice().buffer,
      },
    });
    return navigation;
  };
  assert.deepEqual(await sendSubmit("/api", "token-1"), { path: "/api", rendered: true });
  assert.deepEqual(requests[0], {
    method: "POST",
    path: "/api",
    headers: {
      accept: "text/html,application/xhtml+xml,text/plain;q=0.9,*/*;q=0.8",
      "content-type": "application/x-www-form-urlencoded",
    },
    body: "name=Ada",
  });
  assert.equal(container.children[0].children[1].textContent, "posted");

  assert.deepEqual(await sendSubmit("/api-redirect", "token-2"), { path: "/done", rendered: true });
  assert.equal(requests[2].headers["content-type"], undefined);
  assert.deepEqual(
    requests.slice(1).map(({ method, path }) => ({ method, path })),
    [{ method: "POST", path: "/api-redirect" }, { method: "GET", path: "/done" }],
  );
  assert.equal(container.children[0].children[1].textContent, "redirected");
});
