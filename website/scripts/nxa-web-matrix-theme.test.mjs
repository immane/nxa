import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { patchNxaWebMatrixTheme } from "./nxa-web-matrix-theme.mjs";

const read = (name) => readFileSync(new URL(`../../crates/nxa-server/web/${name}`, import.meta.url), "utf8");

test("website build adds a website-only Matrix theme to the copied nxa Web shell", () => {
  const patched = patchNxaWebMatrixTheme({
    appJs: read("app.js"),
    appCss: read("app.css"),
    indexHtml: read("index.html"),
    zhCn: read("zh-CN.mjs"),
  });
  assert.ok(patched.appJs.includes("'matrix',"));
  assert.ok(patched.appJs.includes("? value : 'matrix'"));
  assert.ok(patched.appJs.includes("applyTheme('matrix')"));
  assert.ok(patched.appJs.includes("localStorage.setItem('nxa.theme.explicit', '1')"));
  assert.ok(patched.appCss.includes(':root[data-theme="matrix"]'));
  assert.ok(patched.appCss.includes('.theme-preview[data-theme="matrix"]'));
  assert.ok(patched.appCss.includes("var(--matrix-rain)"));
  assert.ok(patched.indexHtml.includes('name="theme" value="matrix"'));
  assert.ok(patched.indexHtml.includes("data-i18n>Matrix</span>"));
  assert.ok(patched.zhCn.includes('"Matrix": "矩阵"'));
  assert.ok(patched.zhCn.includes('"Dark · digital rain": "深色 · 数字雨"'));
  const shim = readFileSync(new URL("./nxa-web-transport-shim.js", import.meta.url), "utf8");
  assert.ok(shim.includes('window.localStorage.setItem("nxa.theme", "matrix")'));
});

test("Matrix theme build patch fails when upstream anchors move", () => {
  assert.throws(() => patchNxaWebMatrixTheme({
    appJs: "export {};",
    appCss: "",
    indexHtml: "",
    zhCn: "",
  }), /missing anchor/);
});
