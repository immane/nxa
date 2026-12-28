// Clean local installation outside the repository, activated with a real
// loopback provider and the real Headless child. No user config or credentials.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { execFile, spawnSync } from "node:child_process";
import { once } from "node:events";
import {
  existsSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { gzipSync } from "node:zlib";
import {
  buildArtifact, GOAL_FILES, manifestFor, readGoalSource,
} from "../distribution.mts";
import { load } from "../state.mts";

const binary = resolve(process.env.NXA_TEST_BINARY ?? "target/debug/nxa");
const goalDist = fileURLToPath(new URL("../scripts/goal-dist.mts", import.meta.url));
const packageGoal = fileURLToPath(new URL("../scripts/package-goal.mts", import.meta.url));
const credential = "synthetic-fixture-key";
const source = readGoalSource();
const pinned = JSON.parse(readFileSync(
  new URL("../releases/goal-1.0.0.json", import.meta.url), "utf8"));
function sha(bytes: Buffer) {
  return createHash("sha256").update(bytes).digest("hex");
}

function cli(script: string, args: string[]) {
  const result = spawnSync(process.execPath, [script, ...args], {
    encoding: "utf8", timeout: 15000,
  });
  assert.equal(result.signal, null);
  return result;
}

test("installed Goal activates via loopback, updates, rolls back and removes with data choice", async t => {
  const base = realpathSync(mkdtempSync(join(tmpdir(), "nxa-goal-installed-")));
  const requests: string[] = [];
  const server = createServer(async (req, res) => {
    assert.equal(req.url, "/v1/chat/completions");
    let body = "";
    for await (const chunk of req) body += chunk;
    requests.push(body);
    const event = { choices: [{ index: 0, delta: { content: '["all"]' }, finish_reason: "stop" }] };
    res.writeHead(200, { "content-type": "text/event-stream", connection: "close" });
    res.write(`data: ${JSON.stringify(event)}\n\n`);
    res.end("data: [DONE]\n\n");
  });
  t.after(() => {
    server.close();
    server.closeAllConnections();
    rmSync(base, { recursive: true, force: true });
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const address = server.address();
  assert.ok(address && typeof address === "object");
  const config = join(base, "config.json");
  writeFileSync(config, JSON.stringify({
    revision: 2, providers: [{ id: "mock", display_name: "Mock", adapter: "direct",
      protocol: "chat_completions", endpoint: `http://127.0.0.1:${address.port}/v1`,
      credential: { env: "NXA_FIXTURE_KEY" }, default_model: "test-model" }],
    models: [{ id: "local", provider: "mock", name: "test-model" }], favourites: [], recent: [],
  }));
  const spec = join(base, "spec.json");
  writeFileSync(spec, JSON.stringify({
    objective: "Select a release suite from the installed Goal extension.",
    seconds: 60, maxRuns: 3, maxTests: 1,
    tests: [{ id: "unit", covers: ["cli"] }, { id: "all", covers: ["cli", "web"] }],
  }));
  function invoke(host: string, state: string, expected: number, ...args: string[]) {
    return new Promise<string>((ok, fail) => {
      const child = execFile(process.execPath, [host, state, "/goal", ...args], {
        env: { HOME: base, XDG_CONFIG_HOME: base, NXA_FIXTURE_KEY: credential },
        timeout: 15000, killSignal: "SIGKILL",
      }, (error, stdout, stderr) => {
        if ((stdout + stderr).includes(credential)) {
          fail(new Error("credential in host output"));
        } else if ((error?.code ?? 0) !== expected || error?.signal) {
          const code = error?.signal ?? error?.code ?? 0;
          fail(new Error(`${args[0]}: expected ${expected}; got ${code}: ${stderr}`));
        } else {
          ok(stdout);
        }
      });
      child.on("error", fail);
    });
  }
  const grant = ["--allow-run", binary, config, "local"];
  const makeState = () => mkdtempSync(join(base, "state-"));
  const packed = cli(packageGoal, ["--out", join(base, "artifact")]);
  assert.equal(packed.status, 0, packed.stderr);
  const report = JSON.parse(packed.stdout);
  assert.equal(report.sha256, pinned.sha256);
  assert.equal(report.bytes, pinned.bytes);
  assert.equal(report.installedBytes, pinned.installedBytes);
  const artifactPath = report.artifact;
  const duplicate = cli(packageGoal, ["--out", join(base, "artifact")]);
  assert.notEqual(duplicate.status, 0, "packaging must not overwrite an existing artifact");
  const root = join(base, "goal-install");
  const installed = cli(goalDist, ["install", "--root", root, "--artifact", artifactPath,
    "--sha256", pinned.sha256]);
  assert.equal(installed.status, 0, installed.stderr);
  const first = JSON.parse(installed.stdout);
  assert.equal(first.version, "1.0.0");
  assert.deepEqual(first.versions, ["1.0.0"]);
  const host10 = join(root, "1.0.0", "host.mts");
  assert.equal(first.host, host10);
  assert.equal(host10.startsWith(`${base}/`), true);
  assert.equal(host10.startsWith(resolve(process.cwd(), "extensions")), false);
  assert.equal(existsSync(join(root, "current")), false);
  assert.equal(existsSync(join(root, "installation.json")), false);

  const state1 = makeState();
  const created1 = JSON.parse(await invoke(host10, state1, 0, "create", spec));
  assert.equal(created1.phase, "paused");
  assert.equal(requests.length, 0);
  await invoke(host10, state1, 0, "status");
  const completed1 = JSON.parse(await invoke(host10, state1, 0, "resume", ...grant));
  assert.equal(completed1.phase, "completed");
  assert.deepEqual(completed1.selection, ["all"]);
  assert.equal(requests.length, 1);
  assert.equal(load(state1).phase, "completed");

  const incompatibleFiles = source.files;
  const incompatibleManifest = { ...manifestFor("1.2.0", incompatibleFiles),
    protocol: { min: 2, max: 2 } };
  const incompatibleBytes = gzipSync(Buffer.from(JSON.stringify({
    format: 1, manifest: incompatibleManifest, files: incompatibleFiles,
  }) + "\n"));
  const incompatiblePath = join(base, "1.2.0-incompatible.json.gz");
  writeFileSync(incompatiblePath, incompatibleBytes);
  const rejected = cli(goalDist, ["install", "--root", root, "--artifact", incompatiblePath,
    "--sha256", sha(incompatibleBytes)]);
  assert.equal(rejected.status, 1);
  assert.match(rejected.stderr, /invalid-artifact/);
  assert.equal(existsSync(join(root, "1.2.0")), false);
  assert.equal(cli(goalDist, ["verify", "--root", root, "--version", "1.0.0"]).status, 0);
  assert.equal(requests.length, 1);
  await invoke(host10, state1, 0, "status");

  const marker = "\n// installed compatible 1.1.0\n";
  const nextFiles = { ...source.files, "goal.mts": `${source.files["goal.mts"]}${marker}` };
  const next = buildArtifact("1.1.0", nextFiles);
  assert.deepEqual(next.manifest.files.map(file => file.path), [...GOAL_FILES]);
  const nextPath = join(base, "1.1.0.json.gz");
  writeFileSync(nextPath, next.bytes);
  const updated = cli(goalDist, ["install", "--root", root, "--artifact", nextPath,
    "--sha256", next.sha256]);
  assert.equal(updated.status, 0, updated.stderr);
  const second = JSON.parse(updated.stdout);
  assert.equal(second.version, "1.1.0");
  assert.deepEqual(second.versions, ["1.0.0", "1.1.0"]);
  const host11 = join(root, "1.1.0", "host.mts");
  assert.equal(second.host, host11);
  assert.equal(existsSync(join(root, "current")), false);
  assert.match(readFileSync(join(root, "1.1.0", "goal.mts"), "utf8"),
    /installed compatible 1\.1\.0/);
  await invoke(host11, state1, 0, "status");
  const state2 = makeState();
  await invoke(host11, state2, 0, "create", spec);
  const completed2 = JSON.parse(await invoke(host11, state2, 0, "resume", ...grant));
  assert.equal(completed2.phase, "completed");
  assert.equal(requests.length, 2);

  // Manual rollback activates the retained version directory explicitly.
  assert.equal(existsSync(host10), true);
  assert.doesNotMatch(readFileSync(join(root, "1.0.0", "goal.mts"), "utf8"),
    /installed compatible 1\.1\.0/);
  const state3 = makeState();
  await invoke(host10, state3, 0, "create", spec);
  const completed3 = JSON.parse(await invoke(host10, state3, 0, "resume", ...grant));
  assert.equal(completed3.phase, "completed");
  assert.equal(requests.length, 3);
  assert.equal(cli(goalDist, ["verify", "--root", root, "--version", "1.0.0"]).status, 0);
  assert.equal(cli(goalDist, ["verify", "--root", root, "--version", "1.1.0"]).status, 0);

  const kept = cli(goalDist, ["remove", "--root", root, "--version", "1.1.0"]);
  assert.equal(kept.status, 0, kept.stderr);
  assert.deepEqual(JSON.parse(kept.stdout).deletedData, []);
  assert.equal(existsSync(join(root, "1.1.0")), false);
  assert.equal(existsSync(host11), false);
  assert.equal(existsSync(root), true);
  assert.equal(load(state1).phase, "completed");
  assert.equal(load(state2).phase, "completed");
  assert.equal(load(state3).phase, "completed");
  await invoke(host10, state3, 0, "status");

  const removedData = cli(goalDist, ["remove-data", "--dir", state3]);
  assert.equal(removedData.status, 0, removedData.stderr);
  assert.equal(existsSync(state3), false);
  assert.equal(load(state1).phase, "completed");

  const removedWithData = cli(goalDist, ["remove", "--root", root, "--version", "1.0.0",
    "--delete-data", state2]);
  assert.equal(removedWithData.status, 0, removedWithData.stderr);
  assert.deepEqual(JSON.parse(removedWithData.stdout).deletedData, [state2]);
  assert.equal(existsSync(root), false);
  assert.equal(existsSync(state2), false);
  assert.equal(load(state1).phase, "completed");

  const version = spawnSync(binary, ["--version"], { encoding: "utf8", timeout: 15000 });
  assert.equal(version.status, 0);
  assert.match(version.stdout, /^nxa /);
});
