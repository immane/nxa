import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { patchNxaWebConfirm } from "./nxa-web-confirm-patch.mjs";

const source = readFileSync(new URL("../../crates/nxa-server/web/app.js", import.meta.url), "utf8");

test("website build patches nxa Web confirmations to the host modal hook", () => {
  assert.ok(source.includes("window.confirm("), "upstream app.js should still contain native confirms");
  const patched = patchNxaWebConfirm(source);
  assert.ok(!patched.includes("window.confirm("));
  assert.equal(patched.split("globalThis.confirm(").length - 1, 1);
  assert.ok(patched.includes(
    "return globalThis.nxaConfirm ? globalThis.nxaConfirm(message) : globalThis.confirm(message);",
  ));
  for (const anchor of [
    "async function changeEditor(form, action)",
    "async function startNewSession({ force = false } = {})",
    "async function confirmFree()",
    "function showProviderPreset(key, serviceName)",
    "function showProvider(id)",
    "function showModelCatalog(provider)",
    "function showModel(id)",
    "// The website keeps Provider setup manual while consent-gated Free remains available.",
  ]) {
    assert.ok(patched.includes(anchor), `missing patched symbol: ${anchor}`);
  }
});

test("website build disables automatic Provider setup only in the copied shell", () => {
  const automatic = "if (offerProviderSetup && !state.session && !state.savedView";
  assert.ok(source.includes(automatic), "upstream app.js should keep first-run Provider setup");
  const patched = patchNxaWebConfirm(source);
  assert.ok(!patched.includes(automatic));
  assert.ok(patched.includes(
    "// The website keeps Provider setup manual while consent-gated Free remains available.",
  ));
});

test("website build fails loudly when upstream app.js anchors move", () => {
  assert.throws(() => patchNxaWebConfirm("export {};"), /missing anchor/);
});
