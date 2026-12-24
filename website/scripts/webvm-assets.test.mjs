import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { brotliDecompressSync, gunzipSync } from "node:zlib";
import { compressWebVmPackage } from "./prepare-site.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const read = (relative) => fs.readFileSync(path.join(root, relative), "utf8");

test("the deployed guest contains the current QuickJS runtime and CGI configuration", () => {
  const { image } = JSON.parse(read("website/vendor/webvm/manifest.json"));
  const gzip = fs.readFileSync(path.join(root, "website/vendor/webvm", image.rootfs.path));
  assert.equal(gzip.length, image.rootfs.bytes);
  assert.equal(createHash("sha256").update(gzip).digest("hex"), image.rootfs.sha256);
  const archive = gunzipSync(gzip);
  const files = new Map();
  // The builder writes newc: 110-byte headers, NUL-terminated names and 4-byte alignment.
  const align = (n) => Math.ceil(n / 4) * 4;
  for (let offset = 0; offset < archive.length;) {
    const header = archive.toString("ascii", offset, offset + 110);
    assert.equal(header.slice(0, 6), "070701");
    const size = parseInt(header.slice(54, 62), 16);
    const nameEnd = offset + 110 + parseInt(header.slice(94, 102), 16);
    const name = archive.toString("utf8", offset + 110, nameEnd - 1);
    if (name === "TRAILER!!!") break;
    const start = align(nameEnd);
    files.set(name, archive.subarray(start, start + size));
    offset = align(start + size);
  }
  assert.ok(files.get("usr/bin/qjs")?.length);
  for (const name of ["etc/httpd.conf", "etc/init.d/rcS", "usr/bin/nxa-qjs",
    "usr/share/nxa-webvm/qjs/web.js", "usr/share/nxa-webvm/qjs/run.js"]) {
    assert.equal(files.get(name)?.toString(), read(`packaging/webvm/rootfs/${name}`), name);
  }
});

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
