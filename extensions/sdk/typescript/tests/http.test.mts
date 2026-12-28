import assert from "node:assert/strict";
import {execFileSync} from "node:child_process";
import {readFileSync} from "node:fs";
import {test} from "node:test";
import {HttpClient, HttpControlError, sse} from "../http.mts";
import {SchemaError, validateCreateRequest, validateDiscovery, validateSnapshot, validateSubmitRequest} from "../validate.mts";

const installation = "a".repeat(64);
const grant = "b".repeat(64);
const discovery = {
  protocol: {min: 1, max: 1},
  features: ["session.create", "run.submit", "run.cancel", "run.snapshot", "run.observe",
    "queue.add", "run.steer", "session.restore"],
  models: ["m"], read_only: true, limits: {max_sessions: 1, max_runs: 2, accepted_runs: 0}, epoch: 1,
};

test("generated protocol types are current and runtime validation is strict", () => {
  execFileSync(process.execPath, ["extensions/sdk/typescript/scripts/generate-types.mjs", "--check"]);
  validateDiscovery(discovery);
  assert.equal(validateDiscovery({...discovery, extra: true}).features.length, 8);
  assert.throws(() => validateDiscovery({...discovery, protocol: {min: 2, max: 2}}), SchemaError);
  validateCreateRequest({provider: "mock", model: "m"});
  assert.throws(() => validateCreateRequest({provider: "mock", model: "m", mode: "auto"}), SchemaError);
  assert.throws(() => validateSubmitRequest({input: "hello", mode: "auto"}), SchemaError);
  const snapshot = {run: "r", lifecycle: "active", outcome: null, last_sequence: null,
    content_truncated: false, pending_approvals: [], known_outcomes: []};
  validateSnapshot(snapshot);
  validateSnapshot({...snapshot, extra: true});
  assert.throws(() => validateSnapshot({...snapshot, outcome: "completed"}), SchemaError);
  assert.throws(() => validateSnapshot({...snapshot, lifecycle: "finalized"}), SchemaError);
  const source = readFileSync(new URL("../http.mts", import.meta.url), "utf8");
  assert.doesNotMatch(source, /from ["']node:/, "browser adapter must not import Node modules");
});

test("HTTP adapter omits browser credentials and maps statuses without response bodies", async () => {
  let seen: RequestInit | undefined;
  let requestedUrl = "";
  const client = new HttpClient({
    baseUrl: "http://127.0.0.1:8471/", grant, installation,
    fetch: (async (url: URL | RequestInfo, init?: RequestInit) => {
      requestedUrl = String(url);
      seen = init;
      return new Response(JSON.stringify(discovery), {status: 200,
        headers: {"content-type": "application/json"}});
    }) as typeof fetch,
  });
  assert.deepEqual(await client.discover(), discovery);
  assert.equal(requestedUrl, "http://127.0.0.1:8471/extensions/v1/capabilities");
  const noSlash = new HttpClient({
    baseUrl: "http://127.0.0.1:8471", grant, installation,
    fetch: (async () => new Response(JSON.stringify(discovery), {status: 200})) as typeof fetch,
  });
  assert.equal(noSlash.baseUrl, "http://127.0.0.1:8471/");
  assert.deepEqual(await noSlash.discover(), discovery);
  assert.deepEqual(client.capabilities, discovery);
  assert.equal(seen?.credentials, "omit");
  assert.equal(seen?.redirect, "error");
  assert.equal((seen?.headers as Record<string, string>)["x-nxa-grant"], grant);
  assert.equal((seen?.headers as Record<string, string>)["authorization"], undefined);
  const denied = new HttpClient({
    baseUrl: "http://127.0.0.1:8471/", grant, installation, capabilities: discovery,
    fetch: (async () => new Response('{"error":"secret-body"}', {status: 403})) as typeof fetch,
  });
  await assert.rejects(() => denied.createSession({provider: "mock", model: "m"}, "op"),
    (error: unknown) => error instanceof HttpControlError && error.code === "forbidden"
      && !String(error.message).includes("secret-body"));
  await assert.rejects(() => denied.snapshot("s", "r"),
    (error: unknown) => error instanceof HttpControlError && error.code === "forbidden");
});

test("browser adapter performs create, submit, snapshot and cancel through the closed endpoints", async () => {
  const calls: {url: string; init?: RequestInit}[] = [];
  const snapshotValue = {run: "run-1", lifecycle: "finalized", outcome: "completed",
    last_sequence: 4, content_truncated: false, pending_approvals: [], known_outcomes: []};
  const client = new HttpClient({
    baseUrl: "http://127.0.0.1:8471/", grant, installation,
    fetch: (async (input: URL | RequestInfo, init?: RequestInit) => {
      const url = new URL(String(input));
      calls.push({url: url.pathname, init});
      const body = (): unknown => JSON.parse(String(init?.body));
      if (url.pathname === "/extensions/v1/capabilities") return Response.json(discovery);
      if (url.pathname === "/extensions/v1/sessions" && init?.method === "POST") {
        assert.deepEqual(body(), {provider: "mock", model: "m"});
        return Response.json({session: "session-one"}, {status: 201});
      }
      if (url.pathname === "/extensions/v1/sessions/session-one/runs") {
        const payload = body() as Record<string, unknown>;
        if (payload.delivery === "queue") {
          assert.deepEqual(payload, {input: "queued", delivery: "queue", submission_id: "queue-1"});
          return Response.json({reply: "queued", id: "queue-1"}, {status: 202});
        }
        if (payload.delivery === "steer") {
          assert.deepEqual(payload, {input: "adjust", delivery: "steer", submission_id: "steer-1", run: "run-1"});
          return Response.json({reply: "steering", id: "steer-1"}, {status: 202});
        }
        assert.deepEqual(payload, {input: "hello", profile: "extension"});
        return Response.json({reply: "accepted", run: "run-1"}, {status: 201});
      }
      if (url.pathname === "/extensions/v1/sessions/saved-one/restore") {
        assert.deepEqual(body(), {provider: "mock", model: "m"});
        return Response.json({session: "saved-one", restored: true});
      }
      if (url.pathname === "/extensions/v1/sessions/session-one/snapshot") {
        assert.equal(url.searchParams.get("run"), "run-1");
        return Response.json(snapshotValue);
      }
      if (url.pathname === "/extensions/v1/sessions/session-one/runs/run-1/cancel") {
        assert.deepEqual(body(), {});
        return Response.json({reply: "accepted", run: "run-1"});
      }
      return Response.json({error: "unknown"}, {status: 404});
    }) as typeof fetch,
  });
  await client.discover();
  assert.equal((await client.createSession({provider: "mock", model: "m"}, "create-1")).session, "session-one");
  const submitted = await client.submit("session-one", {input: "hello", profile: "extension"}, "submit-1");
  assert.deepEqual(submitted, {reply: "accepted", run: "run-1"});
  const snapshot = await client.snapshot("session-one", "run-1");
  assert.equal(snapshot.session, "session-one");
  assert.equal(snapshot.outcome, "completed");
  await client.cancel("session-one", "run-1", "cancel-1");
  assert.deepEqual(await client.queue("session-one", {input: "queued"}, "queue-1", "queue-op"),
    {reply: "queued", id: "queue-1"});
  assert.deepEqual(await client.steer("session-one", "run-1", {input: "adjust"}, "steer-1", "steer-op"),
    {reply: "steering", id: "steer-1"});
  assert.deepEqual(await client.restore("saved-one", {provider: "mock", model: "m"}, "restore-op"),
    {session: "saved-one", restored: true});
  assert.deepEqual(calls.map(call => [call.init?.method, call.url]), [
    ["GET", "/extensions/v1/capabilities"],
    ["POST", "/extensions/v1/sessions"],
    ["POST", "/extensions/v1/sessions/session-one/runs"],
    ["GET", "/extensions/v1/sessions/session-one/snapshot"],
    ["POST", "/extensions/v1/sessions/session-one/runs/run-1/cancel"],
    ["POST", "/extensions/v1/sessions/session-one/runs"],
    ["POST", "/extensions/v1/sessions/session-one/runs"],
    ["POST", "/extensions/v1/sessions/saved-one/restore"],
  ]);
  assert.equal((calls[1].init?.headers as Record<string, string>)["x-nxa-operation"], "create-1");
  assert.equal((calls[2].init?.headers as Record<string, string>)["x-nxa-operation"], "submit-1");
  assert.equal((calls[4].init?.headers as Record<string, string>)["x-nxa-operation"], "cancel-1");
  assert.equal((calls[5].init?.headers as Record<string, string>)["x-nxa-operation"], "queue-op");
  assert.equal((calls[6].init?.headers as Record<string, string>)["x-nxa-operation"], "steer-op");
  assert.equal((calls[7].init?.headers as Record<string, string>)["x-nxa-operation"], "restore-op");
});

test("discovery is required and missing features fail closed before any fetch", async () => {
  let fetches = 0;
  const fetch = (async () => {
    fetches++;
    return new Response(JSON.stringify(discovery), {status: 200});
  }) as typeof fetch;
  const unknown = new HttpClient({baseUrl: "http://127.0.0.1:8471/", grant, installation, fetch});
  await assert.rejects(() => unknown.createSession({provider: "mock", model: "m"}, "op"),
    (error: unknown) => error instanceof HttpControlError && error.code === "unsupported");
  await assert.rejects(() => unknown.submit("s", {input: "x"}, "op"),
    (error: unknown) => error instanceof HttpControlError && error.code === "unsupported");
  await assert.rejects(() => unknown.snapshot("s", "r"),
    (error: unknown) => error instanceof HttpControlError && error.code === "unsupported");
  await assert.rejects(() => unknown.cancel("s", "r", "op"),
    (error: unknown) => error instanceof HttpControlError && error.code === "unsupported");
  await assert.rejects(() => unknown.observe("s", "r"),
    (error: unknown) => error instanceof HttpControlError && error.code === "unsupported");
  assert.equal(fetches, 0);
  const partial = new HttpClient({baseUrl: "http://127.0.0.1:8471/", grant, installation, fetch,
    capabilities: {...discovery, features: ["run.snapshot", "future.operation"]}});
  await assert.rejects(() => partial.submit("s", {input: "x"}, "op"),
    (error: unknown) => error instanceof HttpControlError && error.code === "unsupported");
  assert.equal(fetches, 0);
  await partial.discover();
  assert.equal(fetches, 1);
  const discovered = new HttpClient({baseUrl: "http://127.0.0.1:8471/", grant, installation, fetch});
  assert.deepEqual(await discovered.discover(), discovery);
  assert.deepEqual(discovered.capabilities, discovery);
  assert.equal(fetches, 2);
  const badProtocol = new HttpClient({baseUrl: "http://127.0.0.1:8471/", grant, installation,
    fetch: (async () => new Response(JSON.stringify({...discovery, protocol: {min: 2, max: 2}}))) as typeof fetch});
  await assert.rejects(() => badProtocol.discover(),
    (error: unknown) => error instanceof HttpControlError && error.code === "protocol");
  assert.equal(badProtocol.capabilities, undefined);
});

test("SSE parser handles split frames, coalesced events and rejects malformed or oversized input", async () => {
  async function* chunks(parts: string[]) { for (const part of parts) yield new TextEncoder().encode(part); }
  const events = sse(chunks(['data: {"a":1}\n', '\n: ping\n\ndata: {"b":"中"}\n\n']));
  assert.deepEqual((await events.next()).value, {a: 1});
  assert.deepEqual((await events.next()).value, {b: "中"});
  assert.equal((await events.next()).done, true);
  const large = JSON.stringify({payload: "x".repeat(70_000)});
  const coalesced = sse(chunks([`data: ${large}\n\ndata: ${large}\n\n`]), 131_072);
  assert.equal((await coalesced.next()).value.payload.length, 70_000);
  assert.equal((await coalesced.next()).value.payload.length, 70_000);
  assert.equal((await coalesced.next()).done, true);
  await assert.rejects(sse(chunks(["data: nope\n\n"])).next(), /protocol/);
  await assert.rejects(sse(chunks(["x".repeat(100)]), 20).next(), /limit/);
  const abort = new AbortController();
  abort.abort();
  await assert.rejects(sse(chunks(["data: 1\n\n"]), 100, abort.signal).next(), /interrupted/);

  let returned = 0;
  const source = {
    [Symbol.asyncIterator]() {
      return {
        next: async () => ({done: false as const, value: new TextEncoder().encode("data: 1\n\n")}),
        return: async () => {
          returned++;
          return {done: true as const, value: undefined};
        },
      };
    },
  };
  const early = sse(source);
  assert.deepEqual((await early.next()).value, 1);
  await early.return();
  assert.equal(returned, 1);
});

test("SSE byte limit is independent of network chunk boundaries", async () => {
  async function collect(parts: string[], limit: number) {
    const values: unknown[] = [];
    async function* chunks() {
      for (const part of parts) yield new TextEncoder().encode(part);
    }
    for await (const value of sse(chunks(), limit)) values.push(value);
    return values;
  }
  for (const block of ['data: {"a":1}', 'data: {"a":\r\ndata: 1}']) {
    const limit = new TextEncoder().encode(block).length;
    for (const ending of ["\n\n", "\n\r\n", "\r\n\n", "\r\n\r\n"]) {
      const frame = block + ending;
      for (let split = 1; split < frame.length; split++) {
        assert.deepEqual(await collect([frame.slice(0, split), frame.slice(split)], limit), [{a: 1}]);
        await assert.rejects(
          () => collect([frame.slice(0, split), frame.slice(split)], limit - 1), /limit/);
      }
    }
  }
  const oversized = 'data: {"a":10}\n\n';
  for (let split = 1; split < oversized.length; split++) {
    await assert.rejects(() => collect([oversized.slice(0, split), oversized.slice(split)],
      new TextEncoder().encode(oversized).length - 3), /limit/);
  }
});

const projectedStarted = {
  epoch: 1, session: "session-one", run: "run-1", cursor: 0, source_sequence: 0,
  kind: "run.started", terminal: false, detail: {request: "request-one"},
};
const projectedUsage = {
  epoch: 1, session: "session-one", run: "run-1", cursor: 1, source_sequence: 4,
  kind: "usage.updated", terminal: false,
  detail: {input: 2, output: 2, cache_read: null, cache_write: null, finality: "provisional"},
};
const projectedFinished = {
  epoch: 1, session: "session-one", run: "run-1", cursor: 2, source_sequence: 5,
  kind: "run.finished", terminal: true,
  detail: {outcome: "completed", persistence: "ephemeral", error: null},
};

function sseResponse(parts: string[], close = true) {
  const encoder = new TextEncoder();
  const body = new ReadableStream<Uint8Array>({
    start(controller) {
      for (const part of parts) controller.enqueue(encoder.encode(part));
      if (close) controller.close();
    },
  });
  return new Response(body, {status: 200, headers: {"content-type": "text/event-stream"}});
}

function observingClient(fetchImpl: typeof fetch) {
  return new HttpClient({
    baseUrl: "http://127.0.0.1:8471/", grant, installation, capabilities: discovery,
    fetch: fetchImpl,
  });
}

function observingClientWithMax(fetchImpl: typeof fetch, maxFrameBytes: number) {
  return new HttpClient({
    baseUrl: "http://127.0.0.1:8471/", grant, installation, capabilities: discovery,
    fetch: fetchImpl, maxFrameBytes,
  });
}

test("browser observe streams projected events across split frames and requires a terminal", async () => {
  let init: RequestInit | undefined;
  const first = JSON.stringify(projectedStarted);
  const usage = JSON.stringify(projectedUsage);
  const second = JSON.stringify(projectedFinished);
  const client = observingClient((async (_url: URL | RequestInfo, request?: RequestInit) => {
    init = request;
    return sseResponse([
      `data: ${first.slice(0, 23)}`,
      `${first.slice(23)}\n\n: ping\n\n`,
      `data: ${usage}\n\n`,
      `data: ${second.slice(0, 40)}`,
      `${second.slice(40)}\n\n`,
    ]);
  }) as typeof fetch);
  const seen: number[] = [];
  const seenKinds: string[] = [];
  const terminal = await client.observe("session-one", "run-1", event => {
    seen.push(event.cursor);
    seenKinds.push(event.kind);
  });
  assert.deepEqual(seen, [0, 1, 2]);
  assert.deepEqual(seenKinds, ["run.started", "usage.updated", "run.finished"]);
  assert.equal(terminal.kind, "run.finished");
  assert.equal(init?.method, "GET");
  assert.equal(init?.credentials, "omit");
  assert.equal(init?.redirect, "error");
  assert.equal((init?.headers as Record<string, string>)["x-nxa-grant"], grant);

  const missing = observingClient((async () =>
    sseResponse([`data: ${first}\n\n`])) as typeof fetch);
  await assert.rejects(() => missing.observe("session-one", "run-1"),
    (error: unknown) => error instanceof HttpControlError && error.code === "protocol");

  const wrongCursor = observingClient((async () =>
    sseResponse([`data: ${JSON.stringify({...projectedStarted, cursor: 1})}\n\n`])) as typeof fetch);
  await assert.rejects(() => wrongCursor.observe("session-one", "run-1"),
    (error: unknown) => error instanceof HttpControlError && error.code === "protocol");
  let cancelled = 0;
  const stalledBad = observingClient((async () => {
    const encoder = new TextEncoder();
    const stream = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(encoder.encode(
          `data: ${JSON.stringify({...projectedStarted, cursor: 1})}\n\n`));
      },
      cancel() { cancelled++; },
    });
    return new Response(stream, {status: 200});
  }) as typeof fetch);
  await assert.rejects(() => stalledBad.observe("session-one", "run-1"),
    (error: unknown) => error instanceof HttpControlError && error.code === "protocol");
  assert.equal(cancelled, 1);

  const wrongRun = observingClient((async () =>
    sseResponse([`data: ${JSON.stringify({...projectedStarted, run: "other"})}\n\n`])) as typeof fetch);
  await assert.rejects(() => wrongRun.observe("session-one", "run-1"),
    (error: unknown) => error instanceof HttpControlError && error.code === "protocol");
  for (const events of [
    [{...projectedStarted, epoch: 2}, {...projectedFinished, epoch: 2}],
    [{...projectedStarted, source_sequence: 1}, projectedFinished],
    [projectedFinished],
    [{...projectedUsage, cursor: 0, source_sequence: 0}, {...projectedFinished, cursor: 1, source_sequence: 1}],
    [projectedStarted, {...projectedStarted, cursor: 1, source_sequence: 1},
      {...projectedFinished, cursor: 2, source_sequence: 2}],
    [projectedStarted, {...projectedUsage, source_sequence: 0}, projectedFinished],
    [{...projectedStarted, detail: {}}, projectedUsage, projectedFinished],
    [projectedStarted, projectedUsage,
      {...projectedFinished, detail: {outcome: "unknown", persistence: "ephemeral", error: null}}],
  ]) {
    const invalid = observingClient((async () =>
      sseResponse(events.map(event => `data: ${JSON.stringify(event)}\n\n`))) as typeof fetch);
    await assert.rejects(() => invalid.observe("session-one", "run-1"),
      (error: unknown) => error instanceof HttpControlError && error.code === "protocol");
  }
});

test("SDK modules do not depend on application extensions", () => {
  for (const file of ["protocol.mts", "stdio.mts", "http.mts", "validate.mts",
    "protocol.generated.mts"]) {
    const source = readFileSync(new URL(`../${file}`, import.meta.url), "utf8");
    assert.doesNotMatch(source, /apps\//, `${file} must not depend on applications`);
  }
});

test("observe callback mutation cannot change lifecycle or returned event", async () => {
  const client = observingClient((async () =>
    sseResponse([projectedStarted, projectedUsage, projectedFinished]
      .map(event => `data: ${JSON.stringify(event)}\n\n`))) as typeof fetch);
  const received: any[] = [];
  const terminal = await client.observe("session-one", "run-1", event => {
    received.push(event);
    event.kind = "run.finished";
    event.terminal = true;
    event.detail.outcome = "unknown";
  });
  assert.equal(received.length, 3, "callback tampering stopped observation early");
  assert.notEqual(terminal, received[2]);
  assert.notEqual(terminal.detail, received[2].detail);
  assert.equal(terminal.kind, "run.finished");
  assert.equal(terminal.terminal, true);
  assert.equal(terminal.detail.outcome, "completed");
});

test("maxFrameBytes bounds JSON responses and projected SSE frames", async () => {
  const snapshot = {run: "run-1", lifecycle: "finalized", outcome: "completed",
    last_sequence: 4, content_truncated: false, pending_approvals: [], known_outcomes: []};
  const limitedJson = new HttpClient({
    baseUrl: "http://127.0.0.1:8471/", grant, installation, capabilities: discovery,
    maxFrameBytes: 64,
    fetch: (async () => Response.json(snapshot)) as typeof fetch,
  });
  await assert.rejects(() => limitedJson.snapshot("session-one", "run-1"),
    (error: unknown) => error instanceof HttpControlError && error.code === "limit");
  const limitedSse = observingClientWithMax((async () =>
    sseResponse([`data: ${JSON.stringify(projectedStarted)}\n\n`])) as typeof fetch, 64);
  await assert.rejects(() => limitedSse.observe("session-one", "run-1"),
    (error: unknown) => error instanceof HttpControlError && error.code === "limit");
  const projected = [projectedStarted, projectedUsage, projectedFinished];
  const blocks = projected.map(event => `data: ${JSON.stringify(event)}`);
  const exactMax = Math.max(...blocks.map(block => new TextEncoder().encode(block).length));
  const splitFrames = blocks.flatMap(block => [`${block}\n`, "\n"]);
  const exactSse = observingClientWithMax((async () =>
    sseResponse(splitFrames)) as typeof fetch, exactMax);
  assert.equal((await exactSse.observe("session-one", "run-1")).kind, "run.finished");
  for (const maxFrameBytes of [0, -1, 1.5, 1048577]) {
    assert.throws(() => new HttpClient({
      baseUrl: "http://127.0.0.1:8471/", grant, installation, maxFrameBytes,
    }), (error: unknown) => error instanceof HttpControlError && error.code === "invalid");
  }
});

test("snapshot responses must bind the requested run and session", async () => {
  const snapshot = {session: "session-one", run: "run-1", lifecycle: "finalized",
    outcome: "completed", last_sequence: 4, content_truncated: false,
    pending_approvals: [], known_outcomes: []};
  for (const value of [
    {...snapshot, run: "run-2"},
    {...snapshot, session: "session-two"},
  ]) {
    const client = new HttpClient({
      baseUrl: "http://127.0.0.1:8471/", grant, installation, capabilities: discovery,
      fetch: (async () => Response.json(value)) as typeof fetch,
    });
    await assert.rejects(() => client.snapshot("session-one", "run-1"),
      (error: unknown) => error instanceof HttpControlError && error.code === "protocol");
  }
});

test("browser observe honors abort while stalled and fails browser import without Node globals", async () => {
  const controller = new AbortController();
  const stalled = observingClient((async () => {
    const encoder = new TextEncoder();
    const body = new ReadableStream<Uint8Array>({
      start(stream) { stream.enqueue(encoder.encode(`data: ${JSON.stringify(projectedStarted)}\n\n`)); },
    });
    return new Response(body, {status: 200});
  }) as typeof fetch);
  await assert.rejects(
    () => stalled.observe("session-one", "run-1", () => controller.abort(), controller.signal),
    (error: unknown) => error instanceof HttpControlError && error.code === "interrupted",
  );
  const preAborted = new AbortController();
  preAborted.abort();
  await assert.rejects(
    () => stalled.observe("session-one", "run-1", undefined, preAborted.signal),
    (error: unknown) => error instanceof HttpControlError && error.code === "interrupted",
  );
  for (const file of ["http.mts", "validate.mts", "protocol.generated.mts"]) {
    const source = readFileSync(new URL(`../${file}`, import.meta.url), "utf8");
    assert.doesNotMatch(source, /from ["']node:/, `${file} must not import Node modules`);
    assert.doesNotMatch(source, /\b(process\.|Buffer\b|require\(|__dirname|__filename)/,
      `${file} must not reference Node globals`);
  }
});
