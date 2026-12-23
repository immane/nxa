import test from "node:test";
import assert from "node:assert/strict";
import { createPreviewEffects, layerDocument } from "../preview-effects.js";

function withDom(t, { reduced = false } = {}) {
  const appended = [];
  const media = {
    matches: reduced,
    listeners: new Set(),
    addEventListener(type, handler) { this.listeners.add(handler); },
    removeEventListener(type, handler) { this.listeners.delete(handler); },
  };
  const document = {
    body: { append(element) { appended.push(element); } },
    createElement(tag) {
      const element = {
        tag,
        removed: false,
        attrs: {},
        messages: [],
        setAttribute(name, value) { this.attrs[name] = value; },
        remove() { this.removed = true; },
        contentWindow: { postMessage(message) { element.messages.push(message); } },
      };
      return element;
    },
  };
  const previousWindow = globalThis.window;
  const previousDocument = globalThis.document;
  globalThis.window = { matchMedia: () => media };
  globalThis.document = document;
  t.after(() => {
    if (previousWindow === undefined) delete globalThis.window;
    else globalThis.window = previousWindow;
    if (previousDocument === undefined) delete globalThis.document;
    else globalThis.document = previousDocument;
  });
  return { appended, media };
}

test("layer documents escape closing tags and include the strict CSP", () => {
  const html = layerDocument("body{color:red}", 'const x = "</script><script>pwn()</script>";');
  assert.match(html, /Content-Security-Policy/);
  assert.ok(html.includes("\\u003c/script>"));
  assert.ok(!html.includes("</script><script>pwn"));
});

test("generated layers validate input, coalesce signals, throttle mounts and clean up", async (t) => {
  const { appended, media } = withDom(t);
  const active = [];
  const effects = createPreviewEffects((value) => active.push(value));
  t.after(() => effects.dispose());
  const send = (message) => effects.handle(message);

  send({ name: "background", action: "set", css: "", js: "" });
  send({ name: "background", action: "set", css: 1, js: "x" });
  send({ name: "other", action: "set", css: "body{}" });
  assert.equal(appended.length, 0);
  assert.deepEqual(active, []);

  send({ name: "background", action: "set", css: "body{background:red}", js: "document.body.dataset.ok = 1" });
  assert.equal(appended.length, 1);
  assert.deepEqual(active, [true]);
  const frame = appended[0];
  assert.equal(frame.className, "preview-fx preview-background");
  assert.equal(frame.attrs.sandbox, "allow-scripts");
  assert.equal(frame.attrs["aria-hidden"], "true");
  assert.equal(frame.inert, true);
  assert.ok(frame.srcdoc.includes("body{background:red}"));
  assert.ok(frame.srcdoc.includes("document.body.dataset.ok = 1"));

  send({ name: "background", action: "emit", value: 0.25 });
  assert.equal(frame.messages.length, 0);
  frame.onload();
  assert.deepEqual(frame.messages, [{ type: "nxa-signal", value: 0.25 }]);

  send({ name: "background", action: "emit", value: 0.1 });
  send({ name: "background", action: "emit", value: 0.2 });
  send({ name: "background", action: "emit", value: 0.3 });
  send({ name: "background", action: "emit", value: Number.NaN });
  await new Promise((resolve) => setTimeout(resolve, 50));
  assert.deepEqual(frame.messages.at(-1), { type: "nxa-signal", value: 0.3 });
  assert.equal(frame.messages.length, 2);

  send({ name: "background", action: "set", css: "body{background:blue}" });
  assert.equal(appended.length, 1);
  send({ name: "background", action: "clear" });
  assert.equal(frame.removed, true);
  assert.deepEqual(active, [true, false]);
  send({ name: "background", action: "emit", value: 0.5 });
  assert.equal(frame.messages.length, 2);

  await new Promise((resolve) => setTimeout(resolve, 220));
  send({ name: "background", action: "set", css: "body{background:blue}" });
  assert.equal(appended.length, 2);
  assert.deepEqual(active, [true, false, true]);
  send({ name: "effects", action: "set", js: "document.body.dataset.ok = 2" });
  assert.equal(appended.length, 3);
  assert.equal(appended[2].className, "preview-fx preview-effects");
  assert.deepEqual(active, [true, false, true]);
  send({ name: "effects", action: "emit", value: 1 });
  send({ name: "effects", action: "clear" });
  assert.equal(appended[2].removed, true);
  assert.deepEqual(active, [true, false, true]);
  effects.reset();
  assert.equal(appended[1].removed, true);
  assert.deepEqual(active, [true, false, true, false]);
  effects.dispose();
  assert.equal(media.listeners.size, 0);
});

test("reduced motion ignores layer mounts and clears existing layers on change", (t) => {
  const { appended, media } = withDom(t, { reduced: true });
  const active = [];
  const effects = createPreviewEffects((value) => active.push(value));
  t.after(() => effects.dispose());
  effects.handle({ name: "background", action: "set", css: "body{background:red}" });
  assert.equal(appended.length, 0);
  assert.deepEqual(active, []);
  media.matches = false;
  effects.handle({ name: "background", action: "set", css: "body{background:red}" });
  assert.equal(appended.length, 1);
  assert.deepEqual(active, [true]);
  media.matches = true;
  for (const listener of media.listeners) listener();
  assert.equal(appended[0].removed, true);
  assert.deepEqual(active, [true, false]);
});

test("a normal foreground layer follows the workspace and receives the current layout after loading", (t) => {
  const { appended } = withDom(t);
  const workspace = { append: (frame) => appended.push(frame) };
  const effects = createPreviewEffects(() => {}, workspace);
  t.after(() => effects.dispose());
  const first = { regions: { "workspace.frame": { x: 5, y: 10, width: 700, height: 500 } } };
  const second = { regions: { "workspace.frame": { x: 5, y: -40, width: 700, height: 500 } } };
  effects.updateLayout(first);
  effects.handle({ name: "effects", action: "set", blend: "normal", css: "body{}" });
  const [frame] = appended;
  assert.equal(frame.className, "preview-fx preview-effects preview-effects-normal");
  assert.deepEqual(frame.messages, []);
  frame.onload();
  effects.updateLayout(second);
  assert.deepEqual(frame.messages, [
    { type: "nxa-layout", value: first },
    { type: "nxa-layout", value: second },
  ]);
});
