import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { collect, confirm, ready } from "../sdk/protocol.mts";
import type { Frame, Observation } from "../sdk/protocol.mts";
import { frames } from "../sdk/stdio.mts";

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
