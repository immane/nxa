import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import {
  existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync,
  symlinkSync, unlinkSync, writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import type { TestContext } from "node:test";
import { fileURLToPath } from "node:url";
import { gzipSync } from "node:zlib";
import {
  buildArtifact, checkRuntime, DistributionError, GOAL_CAPABILITIES, GOAL_FILES,
  installGoal, manifestFor, readGoalSource, verifyArtifact, verifyGoal,
} from "../distribution.mts";
import { parseSpec } from "../goal.mts";
import { exclusive, load } from "../state.mts";

function source(path: string): string {
  return readFileSync(new URL(`../../../${path}`, import.meta.url), "utf8");
}

const goalDist = fileURLToPath(new URL("../scripts/goal-dist.mts", import.meta.url));
const packageGoal = fileURLToPath(new URL("../scripts/package-goal.mts", import.meta.url));
const sourceGoal = readGoalSource();
const pinned = JSON.parse(readFileSync(
  new URL("../releases/goal-1.0.0.json", import.meta.url), "utf8"));

function tempDir(t: TestContext, prefix = "nxa-goal-dist-") {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), prefix)));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  return dir;
}
function cli(script: string, args: string[]) {
  return spawnSync(process.execPath, [script, ...args], { encoding: "utf8", timeout: 15000 });
}
function sha(bytes: Buffer) {
  return createHash("sha256").update(bytes).digest("hex");
}
function writeArtifact(dir: string, name: string, artifact: { bytes: Buffer }) {
  const path = join(dir, name);
  writeFileSync(path, artifact.bytes);
  return path;
}
function patched(version: string, patch: Record<string, unknown>, filePatch: Record<string, string> = {}) {
  const files = { ...sourceGoal.files, ...filePatch };
  const manifest = { ...manifestFor(version, files), ...patch };
  const bytes = gzipSync(Buffer.from(JSON.stringify({ format: 1, manifest, files }) + "\n"));
  return { bytes, sha256: sha(bytes), manifest };
}
async function goalState(dir: string) {
  mkdirSync(dir, { mode: 0o700 });
  const spec = parseSpec({
    objective: "Keep the local Goal distribution bounded.",
    tests: [{ id: "unit", covers: ["cli"] }, { id: "all", covers: ["cli", "web"] }],
    maxTests: 1, maxRuns: 2, seconds: 60,
  });
  await exclusive(realpathSync(dir), async save => {
    save({ version: 1, id: "goal", spec, deadline: Date.now() + 60_000,
      phase: "paused", attempts: [] });
  });
  return realpathSync(dir);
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

test("distribution identity, closed template and pinned artifact are deterministic", t => {
  const dir = tempDir(t);
  const manifest = sourceGoal.manifest;
  assert.equal(manifest.id, "nxa.goal");
  assert.equal(manifest.version, "1.0.0");
  assert.equal(manifest.node, ">=22.18.0");
  assert.deepEqual(manifest.protocol, { min: 1, max: 1 });
  assert.deepEqual(manifest.requires, [...GOAL_CAPABILITIES]);
  assert.deepEqual(manifest.dependencies, []);
  assert.deepEqual(manifest.commands, ["/goal"]);
  assert.deepEqual(manifest.files.map(file => file.path), [...GOAL_FILES]);
  assert.deepEqual(manifestFor("1.1.0", sourceGoal.files).protocol, { min: 1, max: 1 });

  const first = buildArtifact("1.0.0", sourceGoal.files);
  const second = buildArtifact("1.0.0", sourceGoal.files);
  assert.deepEqual(first.bytes, second.bytes);
  assert.equal(first.sha256, second.sha256);
  assert.deepEqual(Object.keys(pinned).sort(),
    ["artifact", "bytes", "format", "id", "installedBytes", "sha256", "version"]);
  assert.equal(pinned.id, "nxa.goal");
  assert.equal(pinned.version, "1.0.0");
  assert.equal(pinned.artifact, "nxa-goal-1.0.0.json.gz");
  assert.equal(pinned.sha256, first.sha256);
  assert.equal(pinned.bytes, first.artifactBytes);
  assert.equal(pinned.installedBytes, first.installedBytes);

  const packed = cli(packageGoal, ["--out", join(dir, "packed")]);
  assert.equal(packed.status, 0, packed.stderr);
  const report = JSON.parse(packed.stdout);
  assert.equal(report.sha256, pinned.sha256);
  assert.equal(report.bytes, pinned.bytes);
  assert.equal(report.installedBytes, pinned.installedBytes);
  assert.equal(report.files, GOAL_FILES.length);
  assert.deepEqual(readFileSync(report.artifact), first.bytes);
  const parsed = verifyArtifact(first.bytes, pinned.sha256);
  assert.equal(parsed.installedBytes, pinned.installedBytes);
  assert.deepEqual(parsed.manifest, manifest);

  for (const bad of ["1.0", "01.0.0", "1.0.0-beta", "1.0.0.0"]) {
    assert.throws(() => manifestFor(bad, sourceGoal.files), /invalid-version/);
  }
  assert.throws(() => buildArtifact("1.0.0", { ...sourceGoal.files, extra: "x" }), /invalid-source/);
  const missing = { ...sourceGoal.files };
  delete missing["goal.mts"];
  assert.throws(() => buildArtifact("1.0.0", missing as Record<string, string>), /invalid-source/);
});

test("closed manifest template and runtime limits fail closed", t => {
  const dir = tempDir(t);
  const files = sourceGoal.files;
  assert.doesNotThrow(() => checkRuntime());
  assert.doesNotThrow(() => checkRuntime({ platform: "linux", node: "22.18.0" }));
  assert.doesNotThrow(() => checkRuntime({ platform: "darwin", node: "23.1.0" }));
  assert.throws(() => checkRuntime({ platform: "win32" }), /incompatible-platform/);
  assert.throws(() => checkRuntime({ node: "22.17.9" }), /incompatible-node/);
  assert.throws(() => checkRuntime({ node: "21.9.9" }), /incompatible-node/);

  const cases: [Record<string, unknown>, string][] = [
    [{ protocol: { min: 2, max: 2 } }, "invalid-artifact"],
    [{ requires: [...GOAL_CAPABILITIES, "helpers"] }, "invalid-artifact"],
    [{ hosts: ["bun"] }, "invalid-artifact"],
    [{ platforms: ["win32"] }, "invalid-artifact"],
    [{ node: ">=22.0.0" }, "invalid-artifact"],
    [{ dependencies: ["left-pad"] }, "invalid-artifact"],
    [{ commands: ["/other"] }, "invalid-artifact"],
    [{ id: "nxa.other" }, "invalid-artifact"],
    [{ data: { install: "elsewhere", state: "elsewhere" } }, "invalid-artifact"],
    [{ extra: true }, "invalid-artifact"],
  ];
  for (const [patch, code] of cases) {
    const artifact = patched("1.0.0", patch);
    assert.throws(() => verifyArtifact(artifact.bytes, artifact.sha256),
      (error: unknown) => error instanceof DistributionError && error.code === code);
  }
  const wrongFiles = { ...files, "goal.mts": `${files["goal.mts"]}\n// changed\n` };
  const wrongFile = gzipSync(Buffer.from(JSON.stringify({
    format: 1, manifest: manifestFor("1.0.0", files), files: wrongFiles,
  }) + "\n"));
  assert.throws(() => verifyArtifact(wrongFile, sha(wrongFile)), /invalid-artifact/);
  const malformed = gzipSync(Buffer.from(JSON.stringify({
    format: 2, manifest: manifestFor("1.0.0", files), files,
  }) + "\n"));
  assert.throws(() => verifyArtifact(malformed, sha(malformed)), /unsupported-artifact/);
  const extraRoot = gzipSync(Buffer.from(JSON.stringify({
    format: 1, manifest: manifestFor("1.0.0", files), files, extra: true,
  }) + "\n"));
  assert.throws(() => verifyArtifact(extraRoot, sha(extraRoot)), /invalid-artifact/);
  assert.throws(() => verifyArtifact(Buffer.from("not gzip"), sha(Buffer.from("not gzip"))),
    /invalid-artifact/);

  const root = join(dir, "runtime-root");
  const artifact = buildArtifact("1.0.0", files);
  assert.throws(() => installGoal({ root, artifact: artifact.bytes, sha256: artifact.sha256,
    runtime: { node: "22.0.0" } }), /incompatible-node/);
  assert.equal(existsSync(root), false);
});

test("tampered and unpinned artifacts fail before the installation root is touched", t => {
  const dir = tempDir(t);
  const root = join(dir, "root");
  const artifact = buildArtifact("1.0.0", sourceGoal.files);
  const artifactPath = writeArtifact(dir, "good.json.gz", artifact);

  const wrongPin = cli(goalDist, ["install", "--root", root, "--artifact", artifactPath,
    "--sha256", "0".repeat(64)]);
  assert.equal(wrongPin.status, 1);
  assert.match(wrongPin.stderr, /integrity-mismatch/);
  assert.equal(existsSync(root), false);

  const mutated = Buffer.from(artifact.bytes);
  mutated[mutated.length - 1] ^= 0xff;
  const mutatedPath = join(dir, "mutated.json.gz");
  writeFileSync(mutatedPath, mutated);
  const tampered = cli(goalDist, ["install", "--root", root, "--artifact", mutatedPath,
    "--sha256", pinned.sha256]);
  assert.equal(tampered.status, 1);
  assert.match(tampered.stderr, /integrity-mismatch/);
  assert.equal(existsSync(root), false);

  const malformed = cli(goalDist, ["install", "--root", root, "--artifact", artifactPath,
    "--sha256", "A".repeat(64)]);
  assert.equal(malformed.status, 1);
  assert.match(malformed.stderr, /invalid-pin/);
  assert.equal(existsSync(root), false);

  const missing = cli(goalDist, ["install", "--root", root, "--artifact", artifactPath]);
  assert.equal(missing.status, 1);
  assert.match(missing.stderr, /invalid-arguments/);
  assert.equal(existsSync(root), false);
});

test("explicit version install, compatible adjacent update, rejection and manual rollback", t => {
  const dir = tempDir(t);
  const root = join(dir, "root");
  const first = buildArtifact("1.0.0", sourceGoal.files);
  const firstPath = writeArtifact(dir, "1.0.0.json.gz", first);
  const installed = cli(goalDist, ["install", "--root", root, "--artifact", firstPath,
    "--sha256", pinned.sha256]);
  assert.equal(installed.status, 0, installed.stderr);
  const one = JSON.parse(installed.stdout);
  assert.equal(one.version, "1.0.0");
  assert.deepEqual(one.versions, ["1.0.0"]);
  assert.equal(one.directory, join(root, "1.0.0"));
  assert.equal(one.host, join(root, "1.0.0", "host.mts"));
  assert.equal(existsSync(one.directory), true);
  assert.equal(existsSync(join(root, "installation.json")), false);
  assert.equal(existsSync(join(root, "current")), false);
  assert.equal(lstatSync(join(root, "1.0.0", "goal.mts")).isFile(), true);

  const status = cli(goalDist, ["verify", "--root", root, "--version", "1.0.0"]);
  assert.equal(status.status, 0, status.stderr);
  assert.equal(JSON.parse(status.stdout).verified, true);
  const again = cli(goalDist, ["install", "--root", root, "--artifact", firstPath,
    "--sha256", pinned.sha256]);
  assert.equal(again.status, 1);
  assert.match(again.stderr, /already-installed/);

  const marker = "\n// compatible 1.1.0\n";
  const nextFiles = { ...sourceGoal.files, "goal.mts": `${sourceGoal.files["goal.mts"]}${marker}` };
  const next = buildArtifact("1.1.0", nextFiles);
  const nextPath = writeArtifact(dir, "1.1.0.json.gz", next);
  const updated = cli(goalDist, ["install", "--root", root, "--artifact", nextPath,
    "--sha256", next.sha256]);
  assert.equal(updated.status, 0, updated.stderr);
  const second = JSON.parse(updated.stdout);
  assert.equal(second.version, "1.1.0");
  assert.deepEqual(second.versions, ["1.0.0", "1.1.0"]);
  assert.match(readFileSync(join(root, "1.1.0", "goal.mts"), "utf8"), /compatible 1\.1\.0/);
  assert.doesNotMatch(readFileSync(join(root, "1.0.0", "goal.mts"), "utf8"), /compatible 1\.1\.0/);
  assert.equal(cli(goalDist, ["verify", "--root", root, "--version", "1.0.0"]).status, 0);
  assert.equal(cli(goalDist, ["verify", "--root", root, "--version", "1.1.0"]).status, 0);

  for (const [name, version, artifact, code] of [
    ["major", "2.0.0", buildArtifact("2.0.0", sourceGoal.files), /incompatible-version/],
    ["downgrade", "0.9.0", buildArtifact("0.9.0", sourceGoal.files), /incompatible-version/],
    ["template", "1.2.0", patched("1.2.0", { protocol: { min: 2, max: 2 } }), /invalid-artifact/],
    ["pin", "1.2.0", buildArtifact("1.2.0", sourceGoal.files), /integrity-mismatch/],
  ] as [string, string, { bytes: Buffer; sha256?: string }, RegExp][]) {
    const path = writeArtifact(dir, `${name}.json.gz`, artifact);
    const pin = code.source === "integrity-mismatch" ? "f".repeat(64) : artifact.sha256!;
    const result = cli(goalDist, ["install", "--root", root, "--artifact", path, "--sha256", pin]);
    assert.equal(result.status, 1, name);
    assert.match(result.stderr, code, name);
    assert.equal(existsSync(join(root, version)), false);
    const verified = cli(goalDist, ["verify", "--root", root, "--version", "1.1.0"]);
    assert.equal(JSON.parse(verified.stdout).verified, true);
  }

  writeFileSync(join(root, "1.0.0", "goal.mts"),
    `${readFileSync(join(root, "1.0.0", "goal.mts"), "utf8")}// tampered\n`);
  const badOld = cli(goalDist, ["verify", "--root", root, "--version", "1.0.0"]);
  assert.equal(badOld.status, 1);
  assert.match(badOld.stderr, /integrity-mismatch/);
  assert.equal(cli(goalDist, ["verify", "--root", root, "--version", "1.1.0"]).status, 0);
  // Rollback is explicit activation of the retained version directory; no shared pointer exists.
  assert.equal(existsSync(join(root, "1.0.0", "host.mts")), true);
  assert.equal(existsSync(join(root, "current")), false);
  assert.throws(() => verifyGoal(root, "1.0.0"), /integrity-mismatch/);
  const direct = buildArtifact("1.2.0", sourceGoal.files);
  assert.throws(() => installGoal({ root, artifact: direct.bytes, sha256: "0".repeat(64) }),
    /integrity-mismatch/);
});

test("removal keeps user data by default and deletes only verified Goal state explicitly", async t => {
  const dir = tempDir(t);
  const root = join(dir, "root");
  const artifact = buildArtifact("1.0.0", sourceGoal.files);
  const artifactPath = writeArtifact(dir, "1.0.0.json.gz", artifact);
  const install = () => {
    const result = cli(goalDist, ["install", "--root", root, "--artifact", artifactPath,
      "--sha256", pinned.sha256]);
    assert.equal(result.status, 0, result.stderr);
  };
  install();
  const keepState = await goalState(join(dir, "keep"));
  const deleteState = await goalState(join(dir, "delete"));
  const lockedState = await goalState(join(dir, "locked"));

  // A failed multi-directory deletion releases its acquired lock and preserves all data.
  writeFileSync(join(lockedState, "writer.lock"), "0");
  const failedMulti = cli(goalDist, ["remove", "--root", root, "--version", "1.0.0",
    "--delete-data", deleteState, "--delete-data", lockedState]);
  assert.equal(failedMulti.status, 1);
  assert.match(failedMulti.stderr, /active-or-uncertain-writer/);
  assert.equal(existsSync(root), true);
  assert.equal(existsSync(join(deleteState, "goal.json")), true);
  assert.equal(existsSync(join(deleteState, "writer.lock")), false);
  assert.equal(readFileSync(join(lockedState, "writer.lock"), "utf8"), "0");
  unlinkSync(join(lockedState, "writer.lock"));

  const kept = cli(goalDist, ["remove", "--root", root, "--version", "1.0.0"]);
  assert.equal(kept.status, 0, kept.stderr);
  assert.deepEqual(JSON.parse(kept.stdout).deletedData, []);
  assert.equal(existsSync(root), false);
  assert.equal(load(keepState).phase, "paused");
  assert.equal(load(deleteState).phase, "paused");

  install();
  const removed = cli(goalDist, ["remove", "--root", root, "--version", "1.0.0",
    "--delete-data", deleteState]);
  assert.equal(removed.status, 0, removed.stderr);
  assert.deepEqual(JSON.parse(removed.stdout).deletedData, [deleteState]);
  assert.equal(existsSync(root), false);
  assert.equal(existsSync(deleteState), false);
  assert.equal(load(keepState).phase, "paused");

  const removedData = cli(goalDist, ["remove-data", "--dir", keepState]);
  assert.equal(removedData.status, 0, removedData.stderr);
  assert.equal(existsSync(keepState), false);

  writeFileSync(join(lockedState, "writer.lock"), "0");
  install();
  const releaseState = await goalState(join(dir, "release"));
  const failedData = cli(goalDist, ["remove-data", "--dir", releaseState, "--dir", lockedState]);
  assert.equal(failedData.status, 1);
  assert.match(failedData.stderr, /active-or-uncertain-writer/);
  assert.equal(load(releaseState).phase, "paused");
  assert.equal(existsSync(join(releaseState, "writer.lock")), false);
  const locked = cli(goalDist, ["remove", "--root", root, "--version", "1.0.0",
    "--delete-data", lockedState]);
  assert.equal(locked.status, 1);
  assert.match(locked.stderr, /active-or-uncertain-writer/);
  assert.equal(existsSync(root), true);
  assert.equal(existsSync(join(lockedState, "goal.json")), true);
  assert.equal(readFileSync(join(lockedState, "writer.lock"), "utf8"), "0");
  unlinkSync(join(lockedState, "writer.lock"));

  writeFileSync(join(lockedState, "notes.txt"), "keep");
  const unexpected = cli(goalDist, ["remove", "--root", root, "--version", "1.0.0",
    "--delete-data", lockedState]);
  assert.equal(unexpected.status, 1);
  assert.match(unexpected.stderr, /unexpected-entry/);
  assert.equal(existsSync(root), true);
  assert.equal(readFileSync(join(lockedState, "notes.txt"), "utf8"), "keep");
  unlinkSync(join(lockedState, "notes.txt"));

  const wrong = join(dir, "wrong");
  mkdirSync(wrong);
  writeFileSync(join(wrong, "precious.txt"), "keep");
  const refused = cli(goalDist, ["remove", "--root", wrong, "--version", "1.0.0"]);
  assert.equal(refused.status, 1);
  assert.equal(readFileSync(join(wrong, "precious.txt"), "utf8"), "keep");

  const fake = join(dir, "fake");
  mkdirSync(join(fake, "1.0.0"), { recursive: true });
  writeFileSync(join(fake, "1.0.0", "goal.mts"), "keep");
  const refusedFake = cli(goalDist, ["remove", "--root", fake, "--version", "1.0.0"]);
  assert.equal(refusedFake.status, 1);
  assert.equal(readFileSync(join(fake, "1.0.0", "goal.mts"), "utf8"), "keep");

  writeFileSync(join(root, "notes.txt"), "keep");
  const extraEntry = cli(goalDist, ["remove", "--root", root, "--version", "1.0.0"]);
  assert.equal(extraEntry.status, 1);
  assert.match(extraEntry.stderr, /unexpected-entry/);
  assert.equal(readFileSync(join(root, "notes.txt"), "utf8"), "keep");
  unlinkSync(join(root, "notes.txt"));

  // Removal refuses a modified installed file instead of deleting unverified content.
  const goalPath = join(root, "1.0.0", "goal.mts");
  const originalGoal = readFileSync(goalPath, "utf8");
  writeFileSync(goalPath, `${originalGoal}// tampered\n`);
  const tamperedRemove = cli(goalDist, ["remove", "--root", root, "--version", "1.0.0"]);
  assert.equal(tamperedRemove.status, 1);
  assert.match(tamperedRemove.stderr, /integrity-mismatch/);
  assert.equal(existsSync(root), true);
  writeFileSync(goalPath, originalGoal);

  const victim = join(dir, "victim.txt");
  writeFileSync(victim, "precious");
  const installedFile = join(root, "1.0.0", "goal.mts");
  unlinkSync(installedFile);
  symlinkSync(victim, installedFile);
  const symlinked = cli(goalDist, ["remove", "--root", root, "--version", "1.0.0"]);
  assert.equal(symlinked.status, 1);
  assert.match(symlinked.stderr, /invalid-installation/);
  assert.equal(readFileSync(victim, "utf8"), "precious");
  assert.equal(lstatSync(installedFile).isSymbolicLink(), true);
  assert.equal(existsSync(root), true);

  const bad = cli(goalDist, ["remove-data"]);
  assert.equal(bad.status, 1);
  assert.match(bad.stderr, /invalid-arguments/);
  assert.equal(existsSync(victim), true);
});
