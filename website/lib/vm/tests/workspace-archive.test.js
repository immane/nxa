import test from "node:test";
import assert from "node:assert/strict";
import {
  buildWorkspaceArchive,
  decodeTextFile,
  normalizeWorkspacePath,
  parseWorkspaceArchive,
} from "../workspace-archive.js";

const encoder = new TextEncoder();

test("workspace archive round-trips files, directories and long paths", () => {
  const longPath = `assets/${"deep/".repeat(20)}photo.txt`;
  const archive = buildWorkspaceArchive([
    { path: "site", directory: true },
    { path: "site/index.html", data: encoder.encode("<h1>Hi</h1>") },
    { path: "empty.txt", data: new Uint8Array(0) },
    { path: longPath, data: encoder.encode("long path") },
  ]);
  const entries = parseWorkspaceArchive(archive);
  assert.deepEqual(
    entries.filter((entry) => entry.type === "file").map((entry) => entry.path).sort(),
    [longPath, "empty.txt", "site/index.html"].sort(),
  );
  assert.equal(entries.find((entry) => entry.path === "site").type, "directory");
  const html = entries.find((entry) => entry.path === "site/index.html");
  assert.equal(html.type, "file");
  assert.equal(html.size, 11);
  assert.equal(new TextDecoder().decode(html.data), "<h1>Hi</h1>");
  assert.equal(new TextDecoder().decode(entries.find((entry) => entry.path === longPath).data), "long path");

  const longName = `${"n".repeat(120)}.txt`;
  const longEntries = parseWorkspaceArchive(buildWorkspaceArchive([
    { path: longName, data: encoder.encode("gnu long name") },
  ]));
  assert.equal(new TextDecoder().decode(longEntries.find((entry) => entry.path === longName).data), "gnu long name");
});

test("workspace paths reject traversal and absolute paths", () => {
  assert.equal(normalizeWorkspacePath("./site//index.html"), "site/index.html");
  assert.equal(normalizeWorkspacePath("site/../secret"), null);
  assert.equal(normalizeWorkspacePath("/etc/passwd"), null);
  assert.equal(normalizeWorkspacePath("bad\0name"), null);
  assert.throws(() => buildWorkspaceArchive([{ path: "../escape", data: encoder.encode("x") }]));
});

test("corrupt, binary and oversized previews are rejected safely", () => {
  const archive = buildWorkspaceArchive([{ path: "hello.txt", data: encoder.encode("hello") }]);
  assert.equal(decodeTextFile(archive.subarray(0, 512)), null);
  assert.equal(decodeTextFile(encoder.encode("hello")), "hello");
  assert.equal(decodeTextFile(new Uint8Array([0, 1, 2])), null);
  assert.equal(decodeTextFile(encoder.encode("x".repeat(20)), 10), null);
  const corrupt = archive.slice();
  corrupt[0] ^= 1;
  assert.throws(() => parseWorkspaceArchive(corrupt), /checksum/);
});
