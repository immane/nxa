import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { brotliDecompressSync } from "node:zlib";
import { compressWebVmPackage } from "./prepare-site.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const read = (relative) => fs.readFileSync(path.join(root, relative), "utf8");

test("WebVM package compression is Brotli and round-trips", () => {
  const raw = Buffer.from("nxa package test ".repeat(256) + "unique-tail");
  const compressed = compressWebVmPackage(raw);
  assert.ok(compressed.length < raw.length);
  assert.deepEqual(brotliDecompressSync(compressed), raw);
});

test("the website serves Brotli packages with a raw fallback", () => {
  const config = read("website/next.config.mjs");
  assert.match(config, /source: "\/webvm-assets\/br\/:path\*"/);
  assert.match(config, /key: "Content-Encoding", value: "br"/);
  assert.match(config, /key: "Content-Type", value: "application\/octet-stream"/);
  const prepare = read("website/scripts/prepare-site.mjs");
  assert.match(prepare, /url: `\/webvm-assets\/br\/\$\{manifest\.package\.path\}\.br`/);
  assert.match(prepare, /fallbackUrl: `\/webvm-assets\/\$\{manifest\.package\.path\}`/);
  const worker = read("website/lib/vm/worker.js");
  assert.match(worker, /fallbackUrl: input\.package\.fallbackUrl === undefined/);
  assert.match(worker, /return fetchPackageAt\(pkg, pkg\.fallbackUrl\)/);
});

test("BusyBox CGI keeps directory index handling enabled", () => {
  const patch = read(
    "packaging/webvm/patches/busybox/0013-httpd-restore-index-page-when-cgi-is-enabled.patch",
  );
  assert.match(patch, /#if ENABLE_FEATURE_HTTPD_BASIC_AUTH \|\| ENABLE_FEATURE_HTTPD_CGI/);
});
