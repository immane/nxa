import test from "node:test";
import assert from "node:assert/strict";
import { languageForFilename } from "../../editor-languages.js";

test("matches mainstream source and config extensions", () => {
  for (const [filename, expected] of [
    ["index.html", "HTML"],
    ["styles.scss", "SCSS"],
    ["app.ts", "TypeScript"],
    ["app.tsx", "TSX"],
    ["main.py", "Python"],
    ["lib.rs", "Rust"],
    ["main.go", "Go"],
    ["Dockerfile", "Dockerfile"],
    ["schema.sql", "SQL"],
    ["config.yaml", "YAML"],
    ["README.md", "Markdown"],
  ]) {
    assert.equal(languageForFilename(filename)?.name, expected);
  }
});

test("uses safe fallbacks and ignores unknown files", () => {
  assert.equal(languageForFilename("a.jsonc")?.name, "JSON");
  assert.equal(languageForFilename("App.svelte")?.name, "HTML");
  assert.equal(languageForFilename("site/api.qjs")?.name, "JavaScript");
  assert.equal(languageForFilename("notes.unknown"), null);
});
