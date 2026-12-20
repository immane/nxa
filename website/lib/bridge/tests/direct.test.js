import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createDirectBridge } from '../direct.js';
import { BridgeError, ErrorCode } from '../protocol.js';

const ORIGIN = 'https://api.example.test';
const encoder = new TextEncoder();

function request(overrides = {}) {
  return {
    id: 'req-1',
    method: 'POST',
    url: `${ORIGIN}/v1/responses`,
    headers: { Authorization: 'Bearer test', 'Content-Type': 'application/json' },
    body: encoder.encode('{"input":"hi"}'),
    ...overrides,
  };
}

function bridge(overrides = {}) {
  return createDirectBridge({
    allowedOrigins: [ORIGIN],
    generation: 'gen-1',
    timeoutMs: 1000,
    ...overrides,
  });
}

function stream(...chunks) {
  return new ReadableStream({
    start(controller) {
      for (const chunk of chunks) controller.enqueue(chunk);
      controller.close();
    },
  });
}

async function collect(response) {
  const reader = response.body.getReader();
  const chunks = [];
  while (true) {
    const { done, value } = await reader.read();
    if (done) return chunks;
    chunks.push(value);
  }
}

test('advertises a versioned direct handshake', () => {
  const b = bridge();
  assert.deepEqual(b.hello, {
    type: 'hello',
    version: 1,
    mode: 'direct',
    generation: 'gen-1',
    capabilities: ['http-request'],
  });
  assert.deepEqual(b.capabilities(), ['http-request']);
  assert.deepEqual(b.stats(), { active: 0, closed: false });
});

test('passes admitted provider requests to fetch without ambient credentials', async () => {
  let seen;
  const b = bridge({
    fetchImpl: async (url, init) => {
      seen = { url, init };
      return new Response('data: ok\n\n', {
        status: 200,
        headers: { 'content-type': 'text/event-stream', 'x-request-id': 'r1' },
      });
    },
  });
  const response = await b.requestProvider(request());
  assert.equal(response.status, 200);
  assert.equal(response.headers.get('content-type'), 'text/event-stream');
  assert.equal(response.headers.get('x-request-id'), 'r1');
  assert.deepEqual(await collect(response), [encoder.encode('data: ok\n\n')]);
  assert.equal(seen.url, `${ORIGIN}/v1/responses`);
  assert.equal(seen.init.method, 'POST');
  assert.deepEqual(seen.init.headers, {
    authorization: 'Bearer test',
    'content-type': 'application/json',
  });
  assert.deepEqual(seen.init.body, encoder.encode('{"input":"hi"}'));
  assert.equal(seen.init.credentials, 'omit');
  assert.equal(seen.init.redirect, 'manual');
  assert.equal(seen.init.cache, 'no-store');
  assert.ok(seen.init.signal instanceof AbortSignal);
  assert.deepEqual(b.stats(), { active: 0, closed: false });
});

test('rejects an origin outside the allowlist before calling fetch', async () => {
  let calls = 0;
  const b = bridge({ fetchImpl: async () => { calls += 1; } });
  await assert.rejects(
    b.requestProvider(request({ url: 'https://other.example/v1/responses' })),
    (error) => error instanceof BridgeError && error.code === ErrorCode.DENIED,
  );
  assert.equal(calls, 0);
});

test('does not allow cookie, ambient or request-smuggling headers', async () => {
  const b = bridge({ fetchImpl: async () => new Response(null, { status: 204 }) });
  for (const header of [
    'cookie', 'host', 'origin', 'referer', 'content-length', 'transfer-encoding',
    'connection', 'sec-fetch-mode', 'x-forwarded-for', 'proxy-authorization',
  ]) {
    await assert.rejects(
      b.requestProvider(request({ headers: { [header]: 'x' } })),
      (error) => error.code === ErrorCode.DENIED,
      header,
    );
  }
});

test('validates URLs, methods, headers and bodies at the boundary', async () => {
  const b = bridge({ fetchImpl: async () => new Response(null, { status: 204 }) });
  const invalid = [
    request({ url: 'http://api.example.test/v1' }),
    request({ url: 'https://user:pass@api.example.test/v1' }),
    request({ url: `${ORIGIN}/v1#fragment` }),
    request({ method: 'CONNECT' }),
    request({ method: 'GET', body: encoder.encode('no') }),
    request({ headers: { 'bad header': 'x' } }),
    request({ headers: { 'x-test': 'a\r\nb' } }),
    request({ id: '' }),
    request({ body: 'not bytes' }),
  ];
  for (const candidate of invalid) {
    await assert.rejects(
      b.requestProvider(candidate),
      (error) => error instanceof BridgeError && error.code === ErrorCode.INVALID,
      JSON.stringify(candidate),
    );
  }
});

test('refuses redirects and releases the request slot', async () => {
  let cancelled = false;
  const b = bridge({
    fetchImpl: async () => new Response(new ReadableStream({
      cancel() { cancelled = true; },
    }), { status: 307, headers: { location: 'https://elsewhere.example/' } }),
    maxConcurrent: 1,
  });
  await assert.rejects(
    b.requestProvider(request()),
    (error) => error.code === ErrorCode.DENIED && /redirect/.test(error.message),
  );
  assert.equal(cancelled, true);
  assert.deepEqual(b.stats(), { active: 0, closed: false });
});

test('streams chunks with backpressure and enforces the response byte limit', async () => {
  const pulled = [];
  const source = new ReadableStream({
    pull(controller) {
      pulled.push(pulled.length);
      controller.enqueue(encoder.encode('12345'));
      controller.close();
    },
  });
  const b = bridge({
    fetchImpl: async () => new Response(source, { status: 200 }),
    maxResponseBytes: 4,
  });
  await assert.rejects(
    b.requestProvider(request()).then(collect),
    (error) => error.code === ErrorCode.LIMIT,
  );
  assert.deepEqual(b.stats(), { active: 0, closed: false });
  assert.equal(pulled.length, 1);
});

test('streams incrementally without buffering the whole response', async () => {
  const encoded = new ReadableStream({
    start(controller) {
      controller.enqueue(encoder.encode('a'));
      controller.enqueue(encoder.encode('b'));
      controller.close();
    },
  });
  const b = bridge({ fetchImpl: async () => new Response(encoded, { status: 200 }) });
  const response = await b.requestProvider(request());
  const reader = response.body.getReader();
  assert.deepEqual((await reader.read()).value, encoder.encode('a'));
  assert.deepEqual(b.stats(), { active: 1, closed: false });
  assert.deepEqual((await reader.read()).value, encoder.encode('b'));
  assert.equal((await reader.read()).done, true);
  assert.deepEqual(b.stats(), { active: 0, closed: false });
});

test('cancelling a response releases the reader and concurrency slot', async () => {
  let cancelled = false;
  const body = new ReadableStream({
    pull(controller) { controller.enqueue(encoder.encode('first')); },
    cancel() { cancelled = true; },
  });
  const b = bridge({
    fetchImpl: async () => new Response(body, { status: 200 }),
    maxConcurrent: 1,
  });
  const response = await b.requestProvider(request());
  const reader = response.body.getReader();
  await reader.read();
  await assert.rejects(
    b.requestProvider(request({ id: 'req-2' })),
    (error) => error.code === ErrorCode.LIMIT && error.retryable,
  );
  await reader.cancel('done');
  assert.equal(cancelled, true);
  assert.deepEqual(b.stats(), { active: 0, closed: false });
});

test('propagates caller cancellation and times out stalled requests', async () => {
  const pendingFetch = (url, init) => new Promise((resolve, reject) => {
    init.signal.addEventListener('abort', () => reject(init.signal.reason), { once: true });
  });
  const b = bridge({ fetchImpl: pendingFetch, timeoutMs: 25 });
  const controller = new AbortController();
  const waiting = b.requestProvider(request(), { signal: controller.signal });
  controller.abort();
  await assert.rejects(waiting, (error) => error.code === ErrorCode.CANCELLED);
  await assert.rejects(
    b.requestProvider(request()),
    (error) => error.code === ErrorCode.TIMEOUT && error.retryable === false,
  );
  assert.deepEqual(b.stats(), { active: 0, closed: false });
});

function timedStream(t) {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  let source;
  const b = bridge({
    timeoutMs: undefined,
    fetchImpl: async (_, { signal }) => new Response(new ReadableStream({
      start(controller) {
        source = controller;
        signal.addEventListener('abort', () => controller.error(signal.reason), { once: true });
      },
    })),
  });
  return { b, send: () => source.enqueue(encoder.encode('data: ok\n\n')) };
}

test('headers and streamed data renew the 60s idle window, then a stall times out', async (t) => {
  const { b, send } = timedStream(t);
  const response = b.requestProvider(request());
  t.mock.timers.tick(50_000);
  const reader = (await response).body.getReader();
  t.mock.timers.tick(50_000);
  send();
  assert.equal((await reader.read()).done, false);
  t.mock.timers.tick(59_999);
  assert.equal(b.stats().active, 1);
  t.mock.timers.tick(1);
  await assert.rejects(reader.read(), (error) => error.code === ErrorCode.TIMEOUT);
  assert.equal(b.stats().active, 0);
});

test('continuous streaming cannot extend the ten-minute request deadline', async (t) => {
  const { b, send } = timedStream(t);
  const reader = (await b.requestProvider(request())).body.getReader();
  for (let i = 0; i < 11; i += 1) {
    t.mock.timers.tick(50_000);
    send();
    assert.equal((await reader.read()).done, false);
  }
  t.mock.timers.tick(50_000);
  await assert.rejects(reader.read(), (error) => error.code === ErrorCode.TIMEOUT);
  assert.equal(b.stats().active, 0);
});

test('close rejects pending work and future requests', async () => {
  const pending = (url, init) => new Promise((resolve, reject) => {
    init.signal.addEventListener('abort', () => reject(init.signal.reason), { once: true });
  });
  const b = bridge({ fetchImpl: pending });
  const waiting = b.requestProvider(request());
  b.close();
  await assert.rejects(waiting, (error) => error.code === ErrorCode.CANCELLED);
  await assert.rejects(
    b.requestProvider(request()),
    (error) => error.code === ErrorCode.CANCELLED,
  );
  assert.deepEqual(b.stats(), { active: 0, closed: true });
});

test('surfaces a failed fetch without replaying it', async () => {
  let calls = 0;
  const b = bridge({
    fetchImpl: async () => {
      calls += 1;
      throw new TypeError('CORS or network failure');
    },
  });
  await assert.rejects(
    b.requestProvider(request()),
    (error) => error.code === ErrorCode.NETWORK && error.retryable === false,
  );
  assert.equal(calls, 1);
});
