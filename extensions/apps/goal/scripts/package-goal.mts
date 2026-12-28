// Build the deterministic local Goal distribution artifact from allowlisted source files.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import {
  buildArtifact, DistributionError, GOAL_FILES, GOAL_SOURCE_ROOT, goalSourcePath,
  manifestFor, manifestJson, readGoalSource,
} from "../distribution.mts";

function error(code: string): never {
  throw new DistributionError(code);
}
function parseArguments(args: string[]) {
  let out: string | undefined;
  let refresh = false;
  for (let index = 0; index < args.length; index++) {
    if (args[index] === "--out" && out === undefined && index + 1 < args.length) {
      out = args[++index];
    } else if (args[index] === "--refresh-pin" && !refresh) {
      refresh = true;
    } else {
      error("invalid-arguments");
    }
  }
  if (!out) error("invalid-arguments");
  return { out: resolve(out), refresh };
}
function pinFor(artifact: ReturnType<typeof buildArtifact>) {
  const version = artifact.manifest.version;
  return {
    format: 1,
    id: artifact.manifest.id,
    version,
    artifact: `nxa-goal-${version}.json.gz`,
    sha256: artifact.sha256,
    bytes: artifact.artifactBytes,
    installedBytes: artifact.installedBytes,
  };
}
function printSummary(pin: ReturnType<typeof pinFor>, artifactPath: string, files: number) {
  console.log(JSON.stringify({
    id: pin.id,
    version: pin.version,
    artifact: artifactPath,
    artifactFile: pin.artifact,
    sha256: pin.sha256,
    bytes: pin.bytes,
    installedBytes: pin.installedBytes,
    files,
  }));
}
function main(args: string[]) {
  const { out, refresh } = parseArguments(args);
  const distributionPath = join(GOAL_SOURCE_ROOT, "distribution.json");
  if (refresh) {
    let raw: unknown;
    try {
      raw = JSON.parse(readFileSync(distributionPath, "utf8"));
    } catch {
      error("invalid-manifest");
    }
    if (!raw || typeof raw !== "object" || Array.isArray(raw)) error("invalid-manifest");
    const version = (raw as Record<string, unknown>).version;
    if (typeof version !== "string") error("invalid-manifest");
    const files: Record<string, string> = {};
    for (const path of GOAL_FILES) {
      files[path] = readFileSync(goalSourcePath(path), "utf8");
    }
    const manifest = manifestFor(version, files);
    const artifact = buildArtifact(version, files);
    const pin = pinFor(artifact);
    writeFileSync(distributionPath, manifestJson(manifest));
    mkdirSync(join(GOAL_SOURCE_ROOT, "releases"), { recursive: true });
    writeFileSync(join(GOAL_SOURCE_ROOT, "releases", `goal-${version}.json`),
      JSON.stringify(pin, null, 2) + "\n");
    mkdirSync(out, { recursive: true });
    const artifactPath = join(out, pin.artifact);
    writeFileSync(artifactPath, artifact.bytes, { flag: "wx" });
    printSummary(pin, artifactPath, manifest.files.length);
    return;
  }
  const { manifest, files } = readGoalSource(GOAL_SOURCE_ROOT);
  const artifact = buildArtifact(manifest.version, files);
  const expected = pinFor(artifact);
  const releasePath = join(GOAL_SOURCE_ROOT, "releases", `goal-${manifest.version}.json`);
  let actual: unknown;
  try {
    actual = JSON.parse(readFileSync(releasePath, "utf8"));
  } catch {
    error("missing-release-pin");
  }
  if (JSON.stringify(actual) !== JSON.stringify(expected)) error("pinned-release-mismatch");
  mkdirSync(out, { recursive: true });
  const artifactPath = join(out, expected.artifact);
  writeFileSync(artifactPath, artifact.bytes, { flag: "wx" });
  printSummary(expected, artifactPath, manifest.files.length);
}
if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main(process.argv.slice(2));
  } catch (cause) {
    const code = cause instanceof DistributionError ? cause.code : "command-failed";
    console.error(`Distribution error: ${code}`);
    process.exitCode = 1;
  }
}
