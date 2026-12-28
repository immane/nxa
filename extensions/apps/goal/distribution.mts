// Minimal first-party local distribution for the reference Goal host.
// Explicit version directories, pinned gzip bundles and manual activation only.
import { createHash, randomUUID } from "node:crypto";
import {
  closeSync, constants, fstatSync, lstatSync, mkdirSync, openSync, readFileSync,
  readSync, readdirSync, realpathSync, renameSync, rmdirSync, unlinkSync, writeFileSync,
} from "node:fs";
import { basename, dirname, isAbsolute, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { gunzipSync, gzipSync } from "node:zlib";
import { load, privateDirectory } from "./state.mts";

export const GOAL_ID = "nxa.goal";
export const GOAL_VERSION = "1.0.0";
export const GOAL_MIN_NODE = "22.18.0";
export const GOAL_CAPABILITIES = Object.freeze(
  ["sessions", "submit", "submit-read-only", "cancel", "snapshot"]);
export const GOAL_FILES = Object.freeze(
  ["goal.mts", "host.mts", "sdk/protocol.mts", "sdk/stdio.mts", "state.mts"]);
export const GOAL_SOURCE_ROOT = fileURLToPath(new URL(".", import.meta.url));
export const GOAL_SDK_SOURCE_ROOT = fileURLToPath(
  new URL("../../sdk/typescript/", import.meta.url));
const MAX_ARTIFACT = 256 * 1024;
const MAX_BUNDLE = 512 * 1024;
const MAX_FILE = 128 * 1024;
const MAX_MANIFEST = 16 * 1024;
const SEMVER = /^(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})$/;

export class DistributionError extends Error {
  readonly code: string;

  constructor(code: string) {
    super(code);
    this.code = code;
  }
}

function fail(code: string): never {
  throw new DistributionError(code);
}

function sha(value: Buffer | string) {
  return createHash("sha256").update(value).digest("hex");
}

function versionParts(value: unknown, code: string): [number, number, number] {
  if (typeof value !== "string" || !SEMVER.test(value)) fail(code);
  const [major, minor, patch] = value.split(".").map(Number);
  return [major, minor, patch];
}

export function compareVersions(left: string, right: string) {
  const a = versionParts(left, "invalid-version");
  const b = versionParts(right, "invalid-version");
  return a[0] - b[0] || a[1] - b[1] || a[2] - b[2];
}

export function manifestFor(version: string, files: Record<string, string>) {
  versionParts(version, "invalid-version");
  return {
    format: 1,
    id: GOAL_ID,
    version,
    protocol: { min: 1, max: 1 },
    requires: [...GOAL_CAPABILITIES],
    hosts: ["node"],
    platforms: ["darwin", "linux"],
    node: `>=${GOAL_MIN_NODE}`,
    dependencies: [],
    commands: ["/goal"],
    data: {
      install: "operator-chosen-versioned-directory",
      state: "operator-private-goal-directories",
    },
    files: GOAL_FILES.map(path => ({
      path,
      sha256: sha(files[path]),
      bytes: Buffer.byteLength(files[path]),
    })),
  };
}

export type Manifest = ReturnType<typeof manifestFor>;

function parseManifest(value: unknown, files: Record<string, string>, code: string) {
  const version = value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>).version
    : undefined;
  versionParts(version, code);
  const expected = manifestFor(version as string, files);
  if (JSON.stringify(value) !== JSON.stringify(expected)) fail(code);
  return expected;
}

function snapshotFiles(value: unknown, code = "invalid-artifact") {
  if (!value || typeof value !== "object" || Array.isArray(value)) fail(code);
  const record = value as Record<string, unknown>;
  if (Object.keys(record).join(",") !== GOAL_FILES.join(",")) fail(code);
  const files: Record<string, string> = {};
  for (const path of GOAL_FILES) {
    const content = record[path];
    if (typeof content !== "string" || Buffer.byteLength(content) > MAX_FILE) fail(code);
    files[path] = content;
  }
  return files;
}

export function manifestJson(manifest: Manifest) {
  return JSON.stringify(manifest, null, 2) + "\n";
}

function installedBytes(manifest: Manifest, files: Record<string, string>) {
  const manifestBytes = Buffer.byteLength(manifestJson(manifest));
  return GOAL_FILES.reduce(
    (total, path) => total + Buffer.byteLength(files[path]),
    manifestBytes,
  );
}

export function goalSourcePath(
  path: string,
  root = GOAL_SOURCE_ROOT,
  sdkRoot = GOAL_SDK_SOURCE_ROOT,
) {
  return path.startsWith("sdk/") ? join(sdkRoot, path.slice("sdk/".length))
    : join(root, path);
}

export function readGoalSource(root = GOAL_SOURCE_ROOT,
  sdkRoot = GOAL_SDK_SOURCE_ROOT) {
  const files: Record<string, string> = {};
  for (const path of GOAL_FILES) {
    const source = goalSourcePath(path, root, sdkRoot);
    const stat = lstatSync(source);
    if (!stat.isFile() || stat.isSymbolicLink() || stat.size > MAX_FILE) {
      fail("invalid-source");
    }
    files[path] = readFileSync(source, "utf8");
  }
  let raw: unknown;
  try {
    raw = JSON.parse(readFileSync(join(root, "distribution.json"), "utf8"));
  } catch {
    fail("invalid-manifest");
  }
  return { manifest: parseManifest(raw, files, "invalid-manifest"), files };
}

export function buildArtifact(version: string, filesInput: Record<string, string>) {
  const files = snapshotFiles(filesInput, "invalid-source");
  const manifest = manifestFor(version, files);
  const text = JSON.stringify({ format: 1, manifest, files }) + "\n";
  if (Buffer.byteLength(text) > MAX_BUNDLE) fail("artifact-limit");
  const bytes = Buffer.from(gzipSync(Buffer.from(text, "utf8"), { level: 9 }));
  bytes[9] = 0xff; // Normalize zlib's platform-specific gzip OS byte.
  if (!bytes.length || bytes.length > MAX_ARTIFACT) fail("artifact-limit");
  return {
    bytes,
    sha256: sha(bytes),
    artifactBytes: bytes.length,
    installedBytes: installedBytes(manifest, files),
    manifest,
    files,
  };
}

export function verifyArtifact(bytesInput: Buffer, pin: string) {
  if (typeof pin !== "string" || !/^[a-f0-9]{64}$/.test(pin)) fail("invalid-pin");
  if (!Buffer.isBuffer(bytesInput) || !bytesInput.length
      || bytesInput.length > MAX_ARTIFACT) fail("invalid-artifact");
  const digest = sha(bytesInput);
  if (digest !== pin) fail("integrity-mismatch");
  let parsed: unknown;
  try {
    const text = new TextDecoder("utf-8", { fatal: true }).decode(
      gunzipSync(bytesInput, { maxOutputLength: MAX_BUNDLE }),
    );
    parsed = JSON.parse(text);
  } catch {
    fail("invalid-artifact");
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) fail("invalid-artifact");
  const root = parsed as Record<string, unknown>;
  if (Object.keys(root).sort().join(",") !== "files,format,manifest") fail("invalid-artifact");
  if (root.format !== 1) fail("unsupported-artifact");
  const files = snapshotFiles(root.files);
  const manifest = parseManifest(root.manifest, files, "invalid-artifact");
  return {
    sha256: digest,
    artifactBytes: bytesInput.length,
    installedBytes: installedBytes(manifest, files),
    manifest,
    files,
  };
}

export function checkRuntime(runtime: { platform?: string; node?: string } = {}) {
  const platform = runtime.platform ?? process.platform;
  const node = String(runtime.node ?? process.versions.node).split("-")[0];
  if (!["darwin", "linux"].includes(platform)) fail("incompatible-platform");
  versionParts(node, "incompatible-node");
  if (compareVersions(node, GOAL_MIN_NODE) < 0) fail("incompatible-node");
}

function readBuffer(path: string, limit: number, code: string) {
  let fd: number;
  try {
    fd = openSync(path, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
  } catch {
    fail(code);
  }
  try {
    const stat = fstatSync(fd);
    if (!stat.isFile() || stat.size > limit) fail(code);
    const buffer = Buffer.alloc(limit + 1);
    let size = 0;
    while (size <= limit) {
      const count = readSync(fd, buffer, size, buffer.length - size, null);
      if (!count) break;
      size += count;
    }
    if (size !== stat.size) fail(code);
    return buffer.subarray(0, size);
  } finally {
    closeSync(fd);
  }
}

function readText(path: string, limit: number, code: string) {
  try {
    return new TextDecoder("utf-8", { fatal: true }).decode(readBuffer(path, limit, code));
  } catch (error) {
    if (error instanceof DistributionError) throw error;
    fail(code);
  }
}

export function readArtifactFile(path: string) {
  return readBuffer(path, MAX_ARTIFACT, "invalid-artifact");
}

function canonicalRoot(input: string, mustExist: boolean) {
  if (typeof input !== "string" || !isAbsolute(input)) fail("invalid-root");
  const normalized = resolve(input);
  if (normalized === dirname(normalized)) fail("invalid-root");
  const stat = lstatSync(normalized, { throwIfNoEntry: false });
  if (stat) {
    if (stat.isSymbolicLink() || !stat.isDirectory()) fail("invalid-root");
    return realpathSync(normalized);
  }
  if (mustExist) fail("missing-installation");
  const parent = dirname(normalized);
  const parentStat = lstatSync(parent, { throwIfNoEntry: false });
  if (!parentStat || parentStat.isSymbolicLink() || !parentStat.isDirectory()) {
    fail("invalid-root");
  }
  return join(realpathSync(parent), basename(normalized));
}

function checkRoot(root: string) {
  const stat = lstatSync(root, { throwIfNoEntry: false });
  if (!stat || stat.isSymbolicLink() || !stat.isDirectory()
      || realpathSync(root) !== root) {
    fail("invalid-root");
  }
  if (typeof process.getuid === "function" && stat.uid !== process.getuid()) {
    fail("invalid-root");
  }
  if (stat.mode & 0o022) fail("unsafe-root");
}

function installedVersions(root: string) {
  const versions: string[] = [];
  for (const name of readdirSync(root)) {
    versionParts(name, "unexpected-entry");
    const stat = lstatSync(join(root, name));
    if (stat.isSymbolicLink() || !stat.isDirectory()) fail("unexpected-entry");
    versions.push(name);
  }
  return versions.sort(compareVersions);
}

const TOP_ENTRIES = ["manifest.json", "goal.mts", "host.mts", "state.mts", "sdk"];
const SDK_ENTRIES = ["protocol.mts", "stdio.mts"];

function exactEntries(dir: string, expected: string[]) {
  const entries = readdirSync(dir).sort();
  const sorted = [...expected].sort();
  if (entries.length !== sorted.length
      || !entries.every((name, index) => name === sorted[index])) {
    fail("invalid-installation");
  }
}

function checkVersionDir(root: string, version: string) {
  const dir = join(root, version);
  const stat = lstatSync(dir, { throwIfNoEntry: false });
  if (!stat || stat.isSymbolicLink() || !stat.isDirectory()) fail("invalid-installation");
  exactEntries(dir, TOP_ENTRIES);
  for (const name of ["manifest.json", "goal.mts", "host.mts", "state.mts"]) {
    const item = lstatSync(join(dir, name));
    const limit = name === "manifest.json" ? MAX_MANIFEST : MAX_FILE;
    if (item.isSymbolicLink() || !item.isFile() || item.size > limit) {
      fail("invalid-installation");
    }
  }
  const sdk = join(dir, "sdk");
  const sdkStat = lstatSync(sdk);
  if (sdkStat.isSymbolicLink() || !sdkStat.isDirectory()) fail("invalid-installation");
  exactEntries(sdk, SDK_ENTRIES);
  for (const name of SDK_ENTRIES) {
    const item = lstatSync(join(sdk, name));
    if (item.isSymbolicLink() || !item.isFile() || item.size > MAX_FILE) {
      fail("invalid-installation");
    }
  }
  const files: Record<string, string> = {};
  for (const path of GOAL_FILES) {
    files[path] = readText(join(dir, path), MAX_FILE, "invalid-installation");
  }
  let raw: unknown;
  try {
    raw = JSON.parse(readText(join(dir, "manifest.json"), MAX_MANIFEST,
      "invalid-installation"));
  } catch {
    fail("integrity-mismatch");
  }
  if (!raw || typeof raw !== "object" || Array.isArray(raw)
      || (raw as Record<string, unknown>).version !== version) {
    fail("integrity-mismatch");
  }
  return { manifest: parseManifest(raw, files, "integrity-mismatch"), files };
}

function removeIfPresent(path: string) {
  try {
    unlinkSync(path);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
  }
}

function rmdirIfEmpty(path: string) {
  try {
    rmdirSync(path);
  } catch (error) {
    const code = (error as NodeJS.ErrnoException).code;
    if (code !== "ENOENT" && code !== "ENOTEMPTY" && code !== "EEXIST") throw error;
  }
}

export function installGoal(options: {
  root: string;
  artifact: Buffer;
  sha256: string;
  runtime?: { platform?: string; node?: string };
}) {
  const artifact = verifyArtifact(options.artifact, options.sha256);
  checkRuntime(options.runtime);
  const version = artifact.manifest.version;
  const root = canonicalRoot(options.root, false);
  const existed = Boolean(lstatSync(root, { throwIfNoEntry: false }));
  if (existed) checkRoot(root);
  else mkdirSync(root, { mode: 0o700 });
  const stage = join(root, `.pending-${randomUUID()}`);
  const target = join(root, version);
  let published = false;
  try {
    const installed = existed ? installedVersions(root) : [];
    if (installed.includes(version)) fail("already-installed");
    if (installed.length) {
      const latest = installed[installed.length - 1];
      if (compareVersions(version, latest) <= 0
          || versionParts(version, "invalid-version")[0]
            !== versionParts(latest, "invalid-version")[0]) {
        fail("incompatible-version");
      }
    }
    mkdirSync(stage, { mode: 0o700 });
    mkdirSync(join(stage, "sdk"), { mode: 0o700 });
    const entries: [string, string][] = [
      ["manifest.json", manifestJson(artifact.manifest)],
      ...GOAL_FILES.map(path => [path, artifact.files[path]] as [string, string]),
    ];
    for (const [path, text] of entries) {
      writeFileSync(join(stage, path), text, { flag: "wx", mode: 0o600 });
    }
    if (lstatSync(target, { throwIfNoEntry: false })) fail("already-installed");
    renameSync(stage, target);
    published = true;
    const versions = (existed ? installedVersions(root) : [version]).sort(compareVersions);
    return {
      id: GOAL_ID,
      version,
      root,
      directory: target,
      host: join(target, "host.mts"),
      installedBytes: artifact.installedBytes,
      artifactSha256: artifact.sha256,
      versions,
    };
  } finally {
    if (!published) {
      for (const path of ["manifest.json", ...GOAL_FILES]) {
        removeIfPresent(join(stage, path));
      }
      rmdirIfEmpty(join(stage, "sdk"));
      rmdirIfEmpty(stage);
      if (!existed) rmdirIfEmpty(root);
    }
  }
}

export function verifyGoal(rootInput: string, version: string) {
  const root = canonicalRoot(rootInput, true);
  checkRoot(root);
  versionParts(version, "invalid-version");
  installedVersions(root);
  const checked = checkVersionDir(root, version);
  return {
    id: GOAL_ID,
    version,
    verified: true,
    files: GOAL_FILES.length,
    installedBytes: installedBytes(checked.manifest, checked.files),
  };
}

type DataPlan = {
  dir: string;
  goal: string;
  lock: string;
  fd: number | null;
};

function assertGoalFile(goal: string) {
  const stat = lstatSync(goal, { throwIfNoEntry: false });
  if (!stat || stat.isSymbolicLink() || !stat.isFile()) fail("unsafe-data-path");
}

function resolveDataDirs(inputs: string[], root: string | null) {
  const rootReal = root ? realpathSync(root) : null;
  const seen = new Set<string>();
  const dirs: string[] = [];
  for (const input of inputs) {
    if (typeof input !== "string" || !isAbsolute(input)) fail("unsafe-data-path");
    let dir: string;
    try {
      dir = privateDirectory(input);
    } catch {
      fail("unsafe-data-path");
    }
    if (seen.has(dir)) fail("unsafe-data-path");
    seen.add(dir);
    if (rootReal && (dir === rootReal || dir.startsWith(`${rootReal}/`)
        || rootReal.startsWith(`${dir}/`))) {
      fail("unsafe-data-path");
    }
    dirs.push(dir);
  }
  return dirs;
}

function unlinkDataLock(plan: DataPlan) {
  if (plan.fd === null) return;
  const held = fstatSync(plan.fd);
  let current;
  try {
    current = lstatSync(plan.lock);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
    return;
  }
  if (current.dev !== held.dev || current.ino !== held.ino) {
    fail("active-or-uncertain-writer");
  }
  unlinkSync(plan.lock);
}

function closeDataLock(plan: DataPlan) {
  if (plan.fd === null) return;
  const fd = plan.fd;
  plan.fd = null;
  closeSync(fd);
}

function releaseDataLock(plan: DataPlan) {
  if (plan.fd === null) return;
  try {
    unlinkDataLock(plan);
  } finally {
    closeDataLock(plan);
  }
}

function acquireGoalDataDir(dirInput: string): DataPlan {
  let dir: string;
  try {
    dir = privateDirectory(dirInput);
  } catch {
    fail("unsafe-data-path");
  }
  if (dir !== dirInput) fail("unsafe-data-path");
  const initial = readdirSync(dir).sort();
  if (initial.includes("writer.lock")) fail("active-or-uncertain-writer");
  if (initial.length !== 1 || initial[0] !== "goal.json") fail("unexpected-entry");
  const goal = join(dir, "goal.json");
  const lock = join(dir, "writer.lock");
  assertGoalFile(goal);
  let fd: number;
  try {
    fd = openSync(
      lock,
      constants.O_WRONLY | constants.O_CREAT | constants.O_EXCL | constants.O_NOFOLLOW,
      0o600,
    );
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "EEXIST") {
      fail("active-or-uncertain-writer");
    }
    fail("unsafe-data-path");
  }
  const plan: DataPlan = { dir, goal, lock, fd };
  try {
    writeFileSync(fd, String(process.pid));
    const entries = readdirSync(dir).sort();
    if (entries.length !== 2 || entries[0] !== "goal.json" || entries[1] !== "writer.lock") {
      fail("unexpected-entry");
    }
    assertGoalFile(goal);
    try {
      load(dir);
    } catch {
      fail("invalid-goal-state");
    }
    return plan;
  } catch (error) {
    releaseDataLock(plan);
    throw error;
  }
}

function acquireDataPlans(inputs: string[], root: string | null) {
  const dirs = resolveDataDirs(inputs, root);
  const plans: DataPlan[] = [];
  try {
    for (const dir of dirs) plans.push(acquireGoalDataDir(dir));
    return plans;
  } catch (error) {
    for (const plan of plans) releaseDataLock(plan);
    throw error;
  }
}

function deleteGoalData(plan: DataPlan) {
  unlinkSync(plan.goal);
  try {
    // The lock descriptor stays open until the directory is gone.
    unlinkDataLock(plan);
    rmdirSync(plan.dir);
  } finally {
    closeDataLock(plan);
  }
}

export function removeGoal(rootInput: string, version: string, deleteData: string[] = []) {
  const root = canonicalRoot(rootInput, true);
  checkRoot(root);
  versionParts(version, "invalid-version");
  if (!installedVersions(root).includes(version)) fail("missing-version");
  checkVersionDir(root, version);
  const plans = acquireDataPlans(deleteData, root);
  try {
    const dir = join(root, version);
    unlinkSync(join(dir, "manifest.json"));
    for (const path of GOAL_FILES) unlinkSync(join(dir, path));
    rmdirSync(join(dir, "sdk"));
    rmdirSync(dir);
    rmdirIfEmpty(root);
    for (const plan of plans) deleteGoalData(plan);
    return {
      id: GOAL_ID,
      version,
      root,
      removed: true,
      deletedData: plans.map(plan => plan.dir),
    };
  } finally {
    for (const plan of plans) releaseDataLock(plan);
  }
}

export function removeGoalData(inputs: string[]) {
  if (!inputs.length) fail("invalid-arguments");
  const plans = acquireDataPlans(inputs, null);
  try {
    for (const plan of plans) deleteGoalData(plan);
    return { deletedData: plans.map(plan => plan.dir) };
  } finally {
    for (const plan of plans) releaseDataLock(plan);
  }
}
