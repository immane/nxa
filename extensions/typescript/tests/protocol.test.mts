import assert from "node:assert/strict";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { collect, confirm, ControlError, ready } from "../sdk/protocol.mts";
import type { Frame, Observation } from "../sdk/protocol.mts";
import { frames, withSession } from "../sdk/stdio.mts";
import type { Launch } from "../sdk/stdio.mts";

function fixture(name: string): Frame {
  const path = new URL(`../../../crates/nxa-wire/tests/fixtures/${name}.json`, import.meta.url);
  return JSON.parse(readFileSync(path, "utf8"));
}

const reply = { v: 1, kind: "reply", id: "req-run", reply: "accepted",
  result: { model: "m", run: "run-1" } };
const events: Frame[] = [
  fixture("event-run-started"), fixture("event-model-request-started"),
  fixture("event-assistant-text"), fixture("event-model-request-finished"),
  fixture("event-usage"), fixture("event-run-finished"),
].map((frame, seq) => ({ ...frame, seq }));
// The fixture corpus covers a summary and a storage failure separately.
// Assemble an ordinary text task, retaining their wire names and turn IDs.
events[1].payload = { ...events[1].payload as Frame, purpose: "task" };
events[5] = { ...events[5], payload: { type: "run-finished", outcome: "completed",
  persistence: "Ephemeral", error: null, persistence_error: null } };

function read(queue: Frame[], seen: Observation[] = []) {
  return collect(async () => {
    const frame = queue.shift();
    assert.ok(frame, "unexpected additional read");
    return frame;
  }, "sess-1", "m", "req-run", event => seen.push(event));
}

test("old ready cannot silently drop read-only authority", () => {
  const frame = { ...fixture("frame-ready"), workspace: { root: "/work", execution: "local" },
    capabilities: ["sessions", "submit", "cancel", "snapshot"] };
  assert.throws(() => ready(frame, "/work"), /unsupported/);
  frame.capabilities.push("submit-read-only");
  ready(frame, "/work");
  assert.throws(() => ready(frame, "/other"), /protocol/);
  frame.capabilities.push("helpers", "submit-model", "helpers-late-model-v1");
  ready(frame, "/work");
  frame.capabilities = frame.capabilities.filter((name: string) => name !== "submit-read-only");
  assert.throws(() => ready(frame, "/work"), /unsupported/);
});

test("v1 fixture events can precede acceptance, provisional tokens stay unknown", async () => {
  const seen: Observation[] = [];
  const result = await read([...events, reply], seen);
  assert.equal(result.text, (fixture("event-assistant-text").payload as Frame).text);
  assert.equal(result.tokens, null);
  const snapshot = { ...fixture("snapshot"), last_sequence: result.seq, pending_approvals: [],
    known_outcomes: [], content_truncated: false };
  confirm({ ...reply, id: "snapshot", result: snapshot }, "sess-1", result);
  for (const patch of [{ content_truncated: true }, { last_sequence: 9 }, { outcome: "cancelled" }]) {
    assert.throws(() => confirm({ ...reply, id: "snapshot", result: { ...snapshot, ...patch } },
      "sess-1", result), /protocol/);
  }
  assert.deepEqual(seen.map(e => e.type), ["run-started", "run-finished"]);
  const leaked: Observation[] = [];
  await assert.rejects(read([...events, { ...reply, result: { run: "other", model: "m" } }], leaked));
  assert.deepEqual(leaked, []);
});

test("reject foreign, missing, duplicate, discarded, privileged and uncertain evidence", async () => {
  await assert.rejects(read([reply, events[0], { ...fixture("event-model-request-started"), seq: 1 }]),
    /protocol/);
  for (const bad of [
    { session: "foreign" }, { run: "other" }, { seq: 1 }, { seq: 3 },
    { payload: { type: "model-response-discarded", turn: "turn-1" } },
    { payload: fixture("event-approval-required").payload },
    { payload: fixture("event-assistant-reasoning").payload },
    { payload: { type: "assistant-text", turn: "turn-1", text: "x".repeat(8193) } },
  ]) {
    const queue: Frame[] = [...events];
    queue[2] = { ...queue[2], ...bad };
    await assert.rejects(read([reply, ...queue]), /protocol|unsupported|limit/);
  }
  await assert.rejects(read([reply, ...events.slice(0, 5),
    { ...fixture("event-run-finished"), seq: 5 }]), /protocol/);
});

test("stream framing handles split UTF-8, rejects oversize, invalid and partial frames", async () => {
  async function* chunks(parts: Buffer[]) { yield* parts; }
  const frame = Buffer.from('{"v":1,"data":"中"}\n');
  const valid = frames(chunks([frame.subarray(0, -4), frame.subarray(-4)]));
  assert.equal((await valid.next()).value?.data, "中");
  for (const bytes of [Buffer.alloc(1048576, 65), Buffer.from([255, 10]),
    frame.subarray(0, -1), Buffer.from('{"v":2}\n')]) {
    await assert.rejects(frames(chunks([bytes])).next(), /protocol|limit/);
  }
});

test("old and helpers-late-model-v1 ready frames keep stdio read-only and explicit-only", {
  skip: process.platform === "win32",
}, async t => {
  const dir = mkdtempSync(join(tmpdir(), "nxa-sdk-stdio-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const root = join(dir, "workspace");
  mkdirSync(root);
  const wrapper = join(dir, "fake-nxa");
  writeFileSync(wrapper, `#!/usr/bin/env node
const fs = require("node:fs");
const readline = require("node:readline");
const mode = process.env.FAKE_CHILD_MODE ?? "";
const log = process.env.FAKE_CHILD_LOG;
const args = process.argv.slice(2);
const caps = ["sessions", "submit", "cancel", "snapshot"];
if (mode !== "old" && mode !== "late-model-no-read-only") caps.splice(2, 0, "submit-read-only");
if (mode === "late-model" || mode === "late-model-no-read-only") caps.push("helpers", "submit-model", "helpers-late-model-v1");
const write = value => { if (log) fs.appendFileSync(log, JSON.stringify(value) + "\\n"); };
write({ argv: args });
let model = "";
const send = value => process.stdout.write(JSON.stringify({ v: 1, ...value }) + "\\n");
readline.createInterface({ input: process.stdin }).on("line", line => {
  if (!line.trim()) return;
  const request = JSON.parse(line);
  write({ request });
  if (request.kind === "hello") {
    const tools = args[args.indexOf("--tools-root") + 1];
    send({ kind: "ready", protocol: 1, server: "fake-ts-sdk",
      workspace: { root: tools, execution: "local" }, capabilities: caps,
      limits: { max_frame_bytes: 1048576, max_pending_requests: 4, max_sessions: 1 } });
  } else if (request.op === "session.create") {
    model = request.model;
    send({ kind: "reply", id: request.id, reply: "accepted",
      result: { session: "s1", model, helpers: model === "helpers", writable: true } });
  } else if (request.op === "submit") {
    const run = "r1";
    const requestId = request.request;
    send({ kind: "reply", id: request.id, reply: "accepted", result: { model, run } });
    const events = [
      { type: "run-started", request: requestId },
      { type: "context-reduced" },
      { type: "model-request-started", turn: "t1", purpose: "task" },
      { type: "model-request-finished", turn: "t1", response_validated: true },
      { type: "assistant-text", turn: "t1", item: "item-1", text: "hello 世界" },
      { type: "usage", finality: "Final", input: 3, output: 2 },
      { type: "run-finished", outcome: "completed", persistence: "Ephemeral", error: null, persistence_error: null },
    ];
    events.forEach((payload, seq) => send({ kind: "event", session: "s1", run, seq, payload }));
  } else if (request.op === "snapshot") {
    send({ kind: "reply", id: request.id, reply: "accepted", result: {
      session: "s1", run: "r1", lifecycle: "finalized", outcome: "completed", last_sequence: 6,
      content_truncated: false, pending_approvals: [], known_outcomes: [] } });
  }
});
`);
  chmodSync(wrapper, 0o755);
  const config = join(dir, "config.json");
  writeFileSync(config, "{}");
  const log = join(dir, "requests.jsonl");
  const savedMode = process.env.FAKE_CHILD_MODE;
  const savedLog = process.env.FAKE_CHILD_LOG;

  async function runCase(mode: string, model: string, expectedError?: RegExp) {
    rmSync(log, { force: true });
    process.env.FAKE_CHILD_MODE = mode;
    process.env.FAKE_CHILD_LOG = log;
    const launch: Launch = { binary: wrapper, config, model, root };
    const controller = new AbortController();
    const timeout = setTimeout(() => controller.abort(), 5000);
    let result;
    let caught: unknown;
    try {
      await withSession(launch, controller.signal, async session => {
        result = await session.run("request-1", "hello", () => {});
      });
    } catch (error) {
      caught = error;
    } finally {
      clearTimeout(timeout);
      if (savedMode === undefined) delete process.env.FAKE_CHILD_MODE;
      else process.env.FAKE_CHILD_MODE = savedMode;
      if (savedLog === undefined) delete process.env.FAKE_CHILD_LOG;
      else process.env.FAKE_CHILD_LOG = savedLog;
    }
    if (expectedError) {
      assert.ok(caught instanceof ControlError, String(caught));
      assert.match(caught.code, expectedError);
    } else {
      assert.equal(caught, undefined);
      assert.ok(result);
    }
    const entries = readFileSync(log, "utf8").trim().split("\n").map(line => JSON.parse(line));
    return { result, entries };
  }

  for (const mode of ["", "late-model"]) {
    const { result, entries } = await runCase(mode, "m");
    assert.equal(result!.text, "hello 世界");
    const argv: string[] = entries.find(entry => entry.argv).argv;
    assert.ok(argv.includes("--strict-tools"));
    assert.equal(argv[argv.indexOf("--network") + 1], "disabled");
    const requests: Frame[] = entries.filter(entry => entry.request).map(entry => entry.request);
    assert.deepEqual(requests.slice(0, 2).map(request => request.kind), ["hello", "request"]);
    const create = requests.find(request => request.op === "session.create")!;
    assert.equal(create.model, "m");
    assert.equal("helpers" in create, false);
    assert.equal("project_root" in create, false);
    const submit = requests.find(request => request.op === "submit")!;
    assert.equal(submit.read_only, true);
    assert.equal(submit.profile, "plan");
    assert.equal("model" in submit, false);
    for (const forbidden of ["helpers", "allow_helper_edits", "writable", "delegate_start", "delegate_await", "delivery"]) {
      assert.equal(forbidden in submit, false, forbidden);
    }
    assert.deepEqual(new Set(requests.filter(request => request.kind === "request").map(request => request.op)),
      new Set(["session.create", "submit", "snapshot"]));
  }

  {
    const { entries } = await runCase("late-model-no-read-only", "m", /unsupported/);
    const requests: Frame[] = entries.filter(entry => entry.request).map(entry => entry.request);
    assert.deepEqual(requests.map(request => request.kind), ["hello"]);
  }
  {
    const { entries } = await runCase("late-model", "helpers", /protocol/);
    const requests: Frame[] = entries.filter(entry => entry.request).map(entry => entry.request);
    const create = requests.find(request => request.op === "session.create")!;
    assert.equal("helpers" in create, false);
    assert.equal(requests.some(request => request.op === "submit"), false);
  }
});

test("final usage is counted once per turn; provisional and unknown usage stay unknown", async () => {
  async function collectWithUsage(payload: Record<string, unknown>) {
    const queue = events.map(event => ({...event}));
    queue[4] = {...queue[4], payload};
    const seen: Observation[] = [];
    return collect(async () => {
      const next = queue.shift() ?? reply;
      return next;
    }, "sess-1", "m", "req-run", event => seen.push(event));
  }
  const final = await collectWithUsage({
    type: "usage", finality: "Final", input: 10, output: 5, cache_read: 2, cache_write: null,
  });
  assert.equal(final.tokens, 15);
  const unknown = await collectWithUsage({
    type: "usage", finality: "Final", input: 10, output: null, cache_read: null, cache_write: null,
  });
  assert.equal(unknown.tokens, null);
  const provisional = await collectWithUsage({
    type: "usage", finality: "Provisional", input: 10, output: 5, cache_read: null, cache_write: null,
  });
  assert.equal(provisional.tokens, null);
});
