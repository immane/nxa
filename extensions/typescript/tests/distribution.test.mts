import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

function source(path: string): string {
  return readFileSync(new URL(`../../../${path}`, import.meta.url), "utf8");
}

test("extension SDK and host remain separate from the runtime distribution", () => {
  for (const path of ["Cargo.toml", "crates/nxa-cli/Cargo.toml",
    "crates/nxa-cli/src/main.rs", "scripts/package-macos-dmg.sh"]) {
    const text = source(path);
    assert.doesNotMatch(text, /extensions\/(typescript|python|protocol)/,
      `${path} must not bundle or reference extension host/SDK code`);
  }
  const main = source("crates/nxa-cli/src/main.rs");
  assert.doesNotMatch(main, /set_extension_control/,
    "the binary must not install the experimental scoped control adapter");
});

test("the reference host keeps static commands and third-party activation disabled", () => {
  const host = source("extensions/typescript/host.mts");
  assert.doesNotMatch(host, /manifest\.mts|parseManifest|CommandRegistry/,
    "host must not load third-party manifests or dynamic command registries");
  assert.doesNotMatch(host, /\beval\s*\(|new Function\b|import\s*\(/,
    "host must not dynamically evaluate or import extension code");
  assert.match(host, /const command = "\/goal";/);
  assert.doesNotMatch(host, /activateExtension|installExtension|enableExtension/,
    "third-party activation remains disabled until isolation is validated");
  const readme = source("extensions/typescript/README.md");
  assert.match(readme, /Only `resume`, `recover` and `rotate` activate inference/);
  for (const action of ["resume", "recover", "rotate"]) {
    assert.match(readme, new RegExp(`/goal ${action}`));
  }
});
