import assert from "node:assert/strict";
import {execFileSync} from "node:child_process";
import {readFileSync} from "node:fs";
import {test} from "node:test";
import {HttpClient, HttpControlError, sse} from "./sdk/http.mts";
import {SchemaError, validateCreateRequest, validateDiscovery} from "./sdk/validate.mts";

const installation = "a".repeat(64);
const grant = "b".repeat(64);
const discovery = {
  protocol: {min: 1, max: 1}, features: ["session.create", "run.submit", "run.cancel", "run.snapshot"],
  models: ["m"], read_only: true, limits: {max_sessions: 1, max_runs: 2, accepted_runs: 0}, epoch: 1,
};

test("generated protocol types are current and runtime validation is strict", () => {
  execFileSync(process.execPath, ["extensions/scripts/generate-types.mjs", "--check"]);
  validateDiscovery(discovery);
  assert.throws(() => validateDiscovery({...discovery, extra: true}), SchemaError);
  validateCreateRequest({provider: "mock", model: "m"});
  assert.throws(() => validateCreateRequest({provider: "mock", model: "m", mode: "auto"}), SchemaError);
  const source = readFileSync(new URL("./sdk/http.mts", import.meta.url), "utf8");
  assert.doesNotMatch(source, /from ["']node:/, "browser adapter must not import Node modules");
});

test("HTTP adapter omits browser credentials and maps statuses without response bodies", async () => {
  let seen: RequestInit | undefined;
  const client = new HttpClient({
    baseUrl: "http://127.0.0.1:8471/", grant, installation,
    fetch: (async (_url: URL | RequestInfo, init?: RequestInit) => {
      seen = init;
      return new Response(JSON.stringify(discovery), {status: 200,
        headers: {"content-type": "application/json"}});
    }) as typeof fetch,
  });
  assert.deepEqual(await client.discover(), discovery);
  assert.equal(seen?.credentials, "omit");
  assert.equal(seen?.redirect, "error");
  assert.equal((seen?.headers as Record<string, string>)["x-nxa-grant"], grant);
  assert.equal((seen?.headers as Record<string, string>)["authorization"], undefined);
  const denied = new HttpClient({
    baseUrl: "http://127.0.0.1:8471/", grant, installation,
    fetch: (async () => new Response('{"error":"secret-body"}', {status: 403})) as typeof fetch,
  });
  await assert.rejects(() => denied.createSession({provider: "mock", model: "m"}, "op"),
    (error: unknown) => error instanceof HttpControlError && error.code === "forbidden"
      && !String(error.message).includes("secret-body"));
  await assert.rejects(() => denied.snapshot("s", "r"),
    (error: unknown) => error instanceof HttpControlError && error.code === "forbidden");
});

test("SSE parser handles split frames and rejects malformed or oversized input", async () => {
  async function* chunks(parts: string[]) { for (const part of parts) yield new TextEncoder().encode(part); }
  const events = sse(chunks(['data: {"a":1}\n', '\n: ping\n\ndata: {"b":"中"}\n\n']));
  assert.deepEqual((await events.next()).value, {a: 1});
  assert.deepEqual((await events.next()).value, {b: "中"});
  assert.equal((await events.next()).done, true);
  await assert.rejects(sse(chunks(["data: nope\n\n"])).next(), /protocol/);
  await assert.rejects(sse(chunks(["x".repeat(100)]), 20).next(), /limit/);
  const abort = new AbortController();
  abort.abort();
  await assert.rejects(sse(chunks(["data: 1\n\n"]), 100, abort.signal).next(), /interrupted/);
});
