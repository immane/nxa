// A real multicall child and a loopback provider. No user's config or credentials.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";
import type { TestContext } from "node:test";
import { fileURLToPath } from "node:url";
import { load } from "../state.mts";

const binary = resolve(process.env.NXA_TEST_BINARY ?? "target/debug/nxa");
const host = fileURLToPath(new URL("../host.mts", import.meta.url));
const credential = "synthetic-fixture-key";

async function fixture(t: TestContext, respond: (n: number) =>
  string | undefined | Promise<string>, budget: { seconds?: number; maxTokens?: number } = {}) {
  const dir = mkdtempSync(join(tmpdir(), "nxa-control-"));
  const requests: string[] = [];
  const server = createServer(async (req, res) => {
    assert.equal(req.url, "/v1/chat/completions");
    let body = "";
    for await (const chunk of req) body += chunk;
    requests.push(body);
    const content = await respond(requests.length);
    if (content === undefined) return; // held until cancellation
    const event = { choices: [{ index: 0, delta: { content }, finish_reason: "stop" }] };
    res.writeHead(200, { "content-type": "text/event-stream", connection: "close" });
    res.write(`data: ${JSON.stringify(event)}\n\n`);
    res.end("data: [DONE]\n\n");
  });
  t.after(() => {
    server.close();
    server.closeAllConnections();
    rmSync(dir, { recursive: true, force: true });
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const address = server.address();
  assert.ok(address && typeof address === "object");
  const config = join(dir, "config.json");
  writeFileSync(config, JSON.stringify({
    revision: 2, providers: [{ id: "mock", display_name: "Mock", adapter: "direct",
      protocol: "chat_completions", endpoint: `http://127.0.0.1:${address.port}/v1`,
      credential: { env: "NXA_FIXTURE_KEY" }, default_model: "test-model" }],
    models: [{ id: "local", provider: "mock", name: "test-model" }], favourites: [], recent: [],
  }));
  const spec = join(dir, "spec.json");
  writeFileSync(spec, JSON.stringify({
    objective: "Select a release suite.", seconds: 60, maxRuns: 3, maxTests: 1, ...budget,
    tests: [{ id: "unit", covers: ["cli"] }, { id: "all", covers: ["cli", "web"] }],
  }));
  function invoke(expected: number, ...args: string[]) {
    return new Promise<string>((ok, fail) => {
      const child = execFile(process.execPath, [host, dir, "/goal", ...args], {
        env: { HOME: dir, XDG_CONFIG_HOME: dir, NXA_FIXTURE_KEY: credential },
        timeout: 15000, killSignal: "SIGKILL",
      }, (error, stdout, stderr) => {
        if ((stdout + stderr).includes(credential)) fail(new Error("credential in host output"));
        else if ((error?.code ?? 0) !== expected || error?.signal)
          fail(new Error(`${args[0]}: expected ${expected}; got ${error?.signal ?? error?.code ?? 0}, ` +
            `${requests.length} requests: ${stderr}`));
        else ok(stdout);
      });
      current = child;
    });
  }
  let current: ReturnType<typeof execFile>;
  await invoke(0, "create", spec);
  return { requests, dir, invoke, signal: (s: NodeJS.Signals) => current.kill(s),
    async pause() {
      current.kill("SIGINT");
      const [message] = await once(current.stderr!, "data");
      assert.match(String(message), /Pause requested/);
    },
    grant: ["--allow-run", binary, config, "local"] };
}

test("two real runs in one session; only the corrected, verified plan completes", async t => {
  const f = await fixture(t, n => n === 1 ? '["unit"]' : '["all"]');
  await f.invoke(1, "resume");
  await f.invoke(0, "status");
  assert.equal(f.requests.length, 0);
  const report = JSON.parse(await f.invoke(0, "resume", ...f.grant));
  assert.deepEqual(report.selection, ["all"]);
  assert.equal(f.requests.length, 2);
  assert.match(f.requests[1], /Missing labels:.*web/);
  const [first, second] = load(f.dir).attempts;
  assert.equal(first.session, second.session);
  assert.notEqual(first.run, second.run);
  assert.equal(first.outcome, "completed");
  assert.equal(second.outcome, "completed");
  await f.invoke(1, "resume", ...f.grant);
  assert.equal(f.requests.length, 2);
  assert.ok(!readFileSync(join(f.dir, "goal.json"), "utf8").includes(credential));
});

test("lost evidence charges the slot; explicit review creates fresh work without replay", async t => {
  const f = await fixture(t, n => n === 1 ? "x".repeat(9000) : '["all"]');
  await f.invoke(1, "resume", ...f.grant);
  const state = load(f.dir);
  assert.equal(state.phase, "interrupted");
  assert.equal(state.attempts[0].outcome, undefined);
  await f.invoke(1, "resume", ...f.grant);
  await f.invoke(1, "recover", "--reviewed", "stale", ...f.grant);
  assert.equal(f.requests.length, 1);
  await f.invoke(0, "recover", "--reviewed", state.attempts[0].request, ...f.grant);
  const [before, after] = load(f.dir).attempts;
  assert.notEqual(before.session, after.session);
  assert.notEqual(before.request, after.request);
  assert.equal(before.outcome, undefined);
  assert.equal(f.requests.length, 2);
});

test("pause disarms follow-ups; explicit resume uses remaining slots", async t => {
  const f = await fixture(t, async n => {
    if (n !== 1) return '["all"]';
    await f.pause();
    return '["unit"]';
  });
  await f.invoke(2, "resume", ...f.grant);
  assert.equal(load(f.dir).phase, "paused");
  assert.equal(f.requests.length, 1);
  await f.invoke(0, "resume", ...f.grant);
  assert.equal(load(f.dir).attempts.length, 2);
});

test("revoking a live activation stops scheduling and never invents a run outcome", async t => {
  const f = await fixture(t, () => {
    f.signal("SIGTERM");
    return undefined;
  });
  await f.invoke(2, "resume", ...f.grant);
  const state = load(f.dir);
  assert.equal(state.phase, "cancelled");
  assert.equal(state.attempts[0].outcome, undefined);
  await f.invoke(1, "resume", ...f.grant);
  assert.equal(f.requests.length, 1);
});

test("an unanswered model request cannot run past the activation budget or rearm on restart", async t => {
  const f = await fixture(t, () => undefined, { seconds: 2 });
  await f.invoke(1, "resume", ...f.grant);
  const state = load(f.dir);
  assert.equal(state.phase, "interrupted");
  assert.equal(state.attempts[0].outcome, undefined);
  await f.invoke(1, "recover", "--reviewed", state.attempts[0].request, ...f.grant);
  assert.equal(f.requests.length, 1);
});

test("a token ceiling fails closed on a provider without usage", async t => {
  const f = await fixture(t, () => '["all"]', { maxTokens: 10000 });
  const report = JSON.parse(await f.invoke(2, "resume", ...f.grant));
  assert.equal(report.phase, "blocked");
  assert.equal(report.reason, "usage-unknown");
  assert.equal(f.requests.length, 1);
});

test("explicit context rotation uses fresh session and request without transferring grants", async t => {
  const f = await fixture(t, () => '["all"]');
  const created = load(f.dir);
  const rotated = {
    ...created,
    phase: "blocked",
    attempts: [{
      request: "context-1", session: "old-session", run: "old-run",
      outcome: "limit-reached", tokens: 10, selection: [],
    }],
  };
  writeFileSync(join(f.dir, "goal.json"), JSON.stringify(rotated));
  await f.invoke(1, "rotate", ...f.grant);
  await f.invoke(1, "rotate", "--reviewed", "stale", ...f.grant);
  assert.equal(f.requests.length, 0);
  const report = JSON.parse(await f.invoke(0, "rotate", "--reviewed", "context-1", ...f.grant));
  assert.deepEqual(report.selection, ["all"]);
  const state = load(f.dir);
  assert.equal(state.phase, "completed");
  assert.equal(state.attempts.length, 2);
  assert.equal(state.attempts[0].outcome, "limit-reached");
  assert.equal(state.attempts[0].request, "context-1");
  assert.notEqual(state.attempts[1].session, "old-session");
  assert.notEqual(state.attempts[1].request, "context-1");
  assert.equal(f.requests.length, 1);
  assert.ok(!readFileSync(join(f.dir, "goal.json"), "utf8").includes(credential));
  await f.invoke(1, "rotate", "--reviewed", state.attempts[1].request, ...f.grant);

  const exhausted = await fixture(t, () => '["all"]', {});
  const exhaustedGoal = load(exhausted.dir);
  const noSlots = {
    ...exhaustedGoal,
    phase: "blocked",
    spec: {...exhaustedGoal.spec, maxRuns: 1},
    attempts: [{
      request: "context-only", session: "old-session", run: "old-run",
      outcome: "limit-reached", tokens: 10, selection: [],
    }],
  };
  writeFileSync(join(exhausted.dir, "goal.json"), JSON.stringify(noSlots));
  assert.equal(load(exhausted.dir).phase, "blocked");
  await exhausted.invoke(1, "rotate", "--reviewed", "context-only", ...exhausted.grant);
  assert.equal(exhausted.requests.length, 0);

  const atCeiling = await fixture(t, () => '["all"]', { maxTokens: 10 });
  const ceilingGoal = load(atCeiling.dir);
  writeFileSync(join(atCeiling.dir, "goal.json"), JSON.stringify({
    ...ceilingGoal,
    phase: "blocked",
    attempts: [{
      request: "context-ceiling", session: "old-session", run: "old-run",
      outcome: "limit-reached", tokens: 10, selection: [],
    }],
  }));
  await atCeiling.invoke(1, "rotate", "--reviewed", "context-ceiling", ...atCeiling.grant);
  assert.equal(atCeiling.requests.length, 0);
});
