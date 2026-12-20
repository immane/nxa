#!/usr/bin/env node
// P3 Provider Bridge browser smoke. Boots v86 in a Worker, installs nxa,
// drives nxa's guest server API, and verifies Rust provider requests travel
// through the guest Unix socket -> hvc0 -> Worker -> DirectBridge fetch.
//
// Default mode uses a deterministic HTTPS fixture provider on 127.0.0.1:18443.
// --live-free / --live-probe run real zero-key Free routes; provider origins
// come from the WebVM manifest and candidate models from discovery or
// repeatable --live-model flags. Live calls are opt-in.

import { execFileSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs/promises';
import https from 'node:https';
import http from 'node:http';
import path from 'node:path';
import { createRequire } from 'node:module';
import { pathToFileURL } from 'node:url';

function option(name) {
  const index = process.argv.indexOf(`--${name}`);
  if (index < 0 || !process.argv[index + 1]) throw new Error(`missing --${name}`);
  return process.argv[index + 1];
}
function optionValues(name) {
  const values = [];
  for (let index = 0; index < process.argv.length; index += 1) {
    if (process.argv[index] === `--${name}` && process.argv[index + 1]) values.push(process.argv[index + 1]);
  }
  return values;
}
function flag(name) { return process.argv.includes(`--${name}`); }
function assert(condition, message) { if (!condition) throw new Error(message); }
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

const kernel = path.resolve(option('kernel'));
const initrd = path.resolve(option('initrd'));
const packagePath = path.resolve(option('package'));
const buildId = option('build-id');
const v86Dir = path.resolve(option('v86-dir'));
const firmwareDir = path.resolve(option('firmware-dir'));
const outDir = path.resolve(option('out-dir'));
const websiteDir = path.resolve(
  process.argv.includes('--website-dir')
    ? process.argv[process.argv.indexOf('--website-dir') + 1]
    : path.resolve(import.meta.dirname, '../../website'),
);
const playwrightDir = path.resolve(option('playwright-dir'));
const chromiumPath = flag('chromium')
  ? path.resolve(process.argv[process.argv.indexOf('--chromium') + 1]) : undefined;
const timeout = Number(option('timeout'));
const liveFree = flag('live-free');
const liveProbe = flag('live-probe');
const liveMode = liveFree || liveProbe;
const liveModels = optionValues('live-model');
const liveTool = flag('live-tool');
const manifestPath = path.resolve(
  process.argv.includes('--manifest')
    ? process.argv[process.argv.indexOf('--manifest') + 1]
    : path.join(path.dirname(packagePath), 'manifest.json'),
);
if (!Number.isFinite(timeout) || timeout <= 0) throw new Error('--timeout must be milliseconds');

await fs.mkdir(outDir, { recursive: true });
const require = createRequire(import.meta.url);
const playwrightEntry = require.resolve('playwright-core', { paths: [playwrightDir] });
const playwright = await import(pathToFileURL(playwrightEntry).href);
const chromium = playwright.chromium ?? playwright.default?.chromium;
if (!chromium) throw new Error('playwright-core did not export chromium');

const packageBytes = await fs.readFile(packagePath);
const packageSha256 = crypto.createHash('sha256').update(packageBytes).digest('hex');

const fixture = {
  requests: [],
  preflights: 0,
  slowClosed: false,
};
let fixtureServer = null;
const FIXTURE_PORT = 18443;
let providerOrigins = [];
if (liveMode) {
  const manifest = JSON.parse(await fs.readFile(manifestPath, 'utf8'));
  const origins = manifest?.providerBridge?.allowedOrigins;
  if (!Array.isArray(origins) || origins.length === 0
      || origins.some((origin) => typeof origin !== 'string' || !origin.startsWith('https://'))) {
    throw new Error(`manifest has no valid providerBridge.allowedOrigins: ${manifestPath}`);
  }
  providerOrigins = origins;
} else {
  providerOrigins = [`https://127.0.0.1:${FIXTURE_PORT}`];
  const keyPath = path.join(outDir, 'fixture-key.pem');
  const certPath = path.join(outDir, 'fixture-cert.pem');
  execFileSync('openssl', [
    'req', '-x509', '-newkey', 'rsa:2048', '-nodes',
    '-keyout', keyPath, '-out', certPath, '-days', '1',
    '-subj', '/CN=127.0.0.1', '-addext', 'subjectAltName=IP:127.0.0.1',
  ], { stdio: 'ignore' });
  const key = await fs.readFile(keyPath);
  const cert = await fs.readFile(certPath);
  const cors = {
    'access-control-allow-origin': '*',
    'access-control-allow-methods': 'GET, POST, OPTIONS',
    'access-control-allow-headers': 'content-type, authorization',
    'access-control-max-age': '600',
  };
  const sseHead = (response) => {
    response.writeHead(200, {
      ...cors,
      'content-type': 'text/event-stream',
      'cache-control': 'no-cache',
      connection: 'close',
    });
    response.flushHeaders();
  };
  const sseWrite = (response, value) => {
    if (!response.writableEnded && !response.destroyed) {
      response.write(`data: ${JSON.stringify(value)}\n\n`);
    }
  };
  const sseFinish = (response, reason = 'stop', usage = { prompt_tokens: 3, completion_tokens: 2 }) => {
    sseWrite(response, { choices: [{ delta: {}, finish_reason: reason }], usage });
    if (!response.writableEnded && !response.destroyed) {
      response.write('data: [DONE]\n\n');
      response.end();
    }
  };
  const json = (response, status, value) => {
    response.writeHead(status, { ...cors, 'content-type': 'application/json' });
    response.end(JSON.stringify(value));
  };
  fixtureServer = https.createServer({ key, cert }, (request, response) => {
    const url = new URL(request.url, 'https://127.0.0.1');
    if (request.method === 'OPTIONS') {
      fixture.preflights += 1;
      response.writeHead(204, cors);
      response.end();
      return;
    }
    if (request.method === 'GET' && url.pathname.endsWith('/models')) {
      json(response, 200, { object: 'list', data: [{ id: 'bridge-model', object: 'model' }] });
      return;
    }
    if (request.method !== 'POST' || !url.pathname.endsWith('/chat/completions')) {
      json(response, 404, { error: 'not found' });
      return;
    }
    const chunks = [];
    request.on('data', (chunk) => chunks.push(chunk));
    request.on('end', () => {
      const rawBody = Buffer.concat(chunks).toString('utf8');
      let body = {};
      try { body = JSON.parse(rawBody); } catch {}
      const messages = Array.isArray(body.messages) ? body.messages : [];
      const lastUser = [...messages].reverse().find((message) => message.role === 'user');
      const prompt = typeof lastUser?.content === 'string' ? lastUser.content : JSON.stringify(lastUser?.content ?? '');
      const toolMessage = [...messages].reverse().find((message) => message.role === 'tool');
      const record = {
        path: url.pathname,
        method: request.method,
        authorization: request.headers.authorization ?? null,
        origin: request.headers.origin ?? null,
        model: body.model ?? null,
        stream: body.stream ?? null,
        prompt,
        hasToolMessage: Boolean(toolMessage),
        time: Date.now(),
        remotePort: request.socket.remotePort,
      };
      fixture.requests.push(record);
      if (prompt.includes('BRIDGE_NETWORK_FAIL')) {
        // Simulate a cross-origin fetch rejection: the provider responds but
        // omits CORS headers, so the browser rejects reading it as a network
        // error without the server seeing a retry.
        response.writeHead(200, { 'content-type': 'application/json' });
        response.end(JSON.stringify({ choices: [] }));
        return;
      }
      if (prompt.includes('BRIDGE_AUTH_FAIL')) {
        json(response, 401, { error: { message: 'fixture rejected the credential' } });
        return;
      }
      if (prompt.includes('BRIDGE_SLOW')) {
        sseHead(response);
        sseWrite(response, {
          choices: [{ delta: { content: 'browser-slow-start' }, finish_reason: null }],
        });
        let count = 0;
        const timer = setInterval(() => {
          if (response.destroyed || response.writableEnded) {
            clearInterval(timer);
            return;
          }
          count += 1;
          sseWrite(response, {
            choices: [{ delta: { content: 'x' }, finish_reason: null }],
          });
          if (count >= 80) {
            clearInterval(timer);
            sseFinish(response);
          }
        }, 100);
        response.on('close', () => {
          clearInterval(timer);
          fixture.slowClosed = true;
        });
        return;
      }
      if (prompt.includes('BRIDGE_TOOL')) {
        sseHead(response);
        if (!toolMessage) {
          const args = JSON.stringify({
            argv: ['/bin/sh', '-c', 'echo browser-bridge-tool > /workspace/bridge-tool.txt && cat /workspace/bridge-tool.txt'],
          });
          sseWrite(response, {
            choices: [{
              delta: {
                tool_calls: [{
                  index: 0,
                  id: 'call-bridge-1',
                  type: 'function',
                  function: { name: 'host_exec', arguments: args },
                }],
              },
              finish_reason: null,
            }],
          });
          sseFinish(response, 'tool_calls', { prompt_tokens: 5, completion_tokens: 7 });
        } else {
          const content = typeof toolMessage.content === 'string'
            ? toolMessage.content : JSON.stringify(toolMessage.content);
          sseWrite(response, {
            choices: [{ delta: { content: `bridge-tool-result:${content}` }, finish_reason: null }],
          });
          sseFinish(response);
        }
        return;
      }
      sseHead(response);
      const text = prompt.includes('BRIDGE_HELLO') ? 'browser-bridge-ok' : 'browser-bridge-default';
      sseWrite(response, {
        choices: [{ delta: { content: text }, finish_reason: null }],
      });
      sseFinish(response);
    });
  });
  await new Promise((resolve, reject) => {
    fixtureServer.once('error', reject);
    fixtureServer.listen(FIXTURE_PORT, '127.0.0.1', resolve);
  });
}

const config = {
  protocolVersion: 1,
  guestBuildId: buildId,
  v86: {
    moduleUrl: '/v86/libv86.mjs',
    wasmUrl: '/v86/v86.wasm',
    biosUrl: '/firmware/seabios.bin',
    vgaBiosUrl: '/firmware/vgabios.bin',
  },
  kernelUrl: '/image/bzImage',
  initrdUrl: '/image/rootfs.cpio.gz',
  package: {
    url: '/package/nxa-i686-linux-musl',
    bytes: packageBytes.length,
    sha256: packageSha256,
  },
  cmdline: 'console=ttyS0,115200 rdinit=/init panic=-1',
  memoryBytes: 128 * 1024 * 1024,
  allowedPorts: [],
  providerBridge: { mode: 'direct', allowedOrigins: providerOrigins },
  installTimeoutMs: 90000,
  bootTimeoutMs: 60000,
};

const vmModules = new Set([
  'worker.js', 'client.js', 'sandbox.js', 'guest-channels.js', 'installer-protocol.js',
  'guest-port-limits.js', 'provider-bridge-host.js', 'provider-bridge-protocol.js',
]);
const bridgeModules = new Set(['direct.js', 'offline.js', 'protocol.js', 'index.js', 'relay.js']);
const storageModules = new Set(['checkpoint-store.js']);

const harnessHtml = `<!doctype html>
<meta charset="utf-8"><title>P3 Provider Bridge harness</title>
<script type="module">
import { createGuestVmClient } from '/lib/vm/client.js';
window.__p3 = { ready: false, error: null, client: null };
const encoder = new TextEncoder();
const decoder = new TextDecoder();
function concat(left, right) {
  const out = new Uint8Array(left.length + right.length);
  out.set(left, 0);
  out.set(right, left.length);
  return out;
}
function findSeparator(bytes) {
  for (let i = 0; i + 1 < bytes.length; i += 1) {
    if (bytes[i] === 10 && bytes[i + 1] === 10) return i;
  }
  return -1;
}
async function boot() {
  const response = await fetch('/webvm/config.json', { cache: 'no-store' });
  if (!response.ok) throw new Error('config failed');
  const config = await response.json();
  const client = await createGuestVmClient({ config });
  window.__p3.client = client;
  await client.waitReady(120000);
  window.__p3.ready = true;
  window.__p3.createSession = async (provider, model) => {
    const result = await client.request({
      method: 'POST',
      path: '/sessions',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(model ? { provider, model } : { provider }),
    });
    let session = null;
    try { session = JSON.parse(decoder.decode(result.body)).session; } catch {}
    return { status: result.status, session, body: decoder.decode(result.body) };
  };
  window.__p3.catalog = async (preset) => {
    const result = await client.request({
      method: 'POST',
      path: '/config/model-catalog',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ preset }),
    });
    let parsed = null;
    try { parsed = JSON.parse(decoder.decode(result.body)); } catch {}
    return { status: result.status, models: parsed?.models ?? null, body: decoder.decode(result.body) };
  };
  window.__p3.run = async (session, input, options = {}) => {
    const started = await client.request({
      method: 'POST',
      path: '/sessions/' + encodeURIComponent(session) + '/runs',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ input }),
    });
    if (started.status !== 201) {
      return { error: 'run start status ' + started.status, body: decoder.decode(started.body) };
    }
    const run = JSON.parse(decoder.decode(started.body)).run;
    const stream = await client.openStream({
      method: 'GET',
      path: '/sessions/' + encodeURIComponent(session) + '/runs/' + encodeURIComponent(run) + '/events',
    });
    const status = stream.status;
    if (status !== 200) return { error: 'events status ' + status, run };
    const deadline = Date.now() + (options.timeoutMs || 30000);
    const events = [];
    let buffer = new Uint8Array(0);
    let cancelSent = false;
    let cancelStatus = null;
    const handleEvent = async (event) => {
      events.push(event);
      if (options.cancelOnText && !cancelSent && JSON.stringify(event).includes(options.cancelOnText)) {
        cancelSent = true;
        const reply = await client.request({
          method: 'POST',
          path: '/sessions/' + encodeURIComponent(session) + '/runs/' + encodeURIComponent(run) + '/cancel',
          headers: { 'content-type': 'application/json' },
          body: '{}',
        });
        cancelStatus = reply.status;
      }
      return event.terminal === true;
    };
    for (;;) {
      let separator = findSeparator(buffer);
      while (separator >= 0) {
        const frame = buffer.slice(0, separator);
        buffer = buffer.slice(separator + 2);
        const text = decoder.decode(frame);
        for (const line of text.split('\\n')) {
          if (line.startsWith('data: ')) {
            const payload = line.slice(6).replace(/\\r$/, '');
            if (payload !== '[DONE]') {
              const event = JSON.parse(payload);
              if (await handleEvent(event)) {
                return { run, status, events, cancelSent, cancelStatus, terminal: event };
              }
            }
          }
        }
        separator = findSeparator(buffer);
      }
      const remaining = deadline - Date.now();
      if (remaining <= 0) {
        await stream.cancel().catch(() => {});
        return { run, timeout: true, events, cancelSent, cancelStatus };
      }
      let chunk;
      try {
        const readPromise = stream.read();
        const timeoutPromise = new Promise((resolve) => {
          setTimeout(() => resolve('__timeout__'), Math.max(1, remaining));
        });
        const value = await Promise.race([readPromise, timeoutPromise]);
        if (value === '__timeout__') {
          await stream.cancel().catch(() => {});
          return { run, timeout: true, events, cancelSent, cancelStatus };
        }
        chunk = value;
      } catch (error) {
        if (error && error.name === 'ChannelTimeoutError') continue;
        return { run, error: String(error), events, cancelSent, cancelStatus };
      }
      if (chunk === null) return { run, closed: true, events, cancelSent, cancelStatus };
      buffer = concat(buffer, chunk);
    }
  };
}
boot().catch((error) => { window.__p3.error = String(error && error.stack || error); });
</script>`;

const fixedRoutes = new Map([
  ['/v86/libv86.mjs', { file: path.join(v86Dir, 'build/libv86.mjs'), type: 'text/javascript; charset=utf-8' }],
  ['/v86/v86.wasm', { file: path.join(v86Dir, 'build/v86.wasm'), type: 'application/wasm' }],
  ['/firmware/seabios.bin', { file: path.join(firmwareDir, 'seabios.bin'), type: 'application/octet-stream' }],
  ['/firmware/vgabios.bin', { file: path.join(firmwareDir, 'vgabios.bin'), type: 'application/octet-stream' }],
  ['/image/bzImage', { file: kernel, type: 'application/octet-stream' }],
  ['/image/rootfs.cpio.gz', { file: initrd, type: 'application/octet-stream' }],
]);

const server = http.createServer(async (request, response) => {
  try {
    const pathname = new URL(request.url, 'http://localhost').pathname;
    if (pathname === '/') {
      const body = new TextEncoder().encode(harnessHtml);
      response.writeHead(200, {
        'content-type': 'text/html; charset=utf-8',
        'content-length': body.length,
        'cache-control': 'no-store',
      });
      response.end(body);
      return;
    }
    if (pathname === '/webvm/config.json') {
      const body = new TextEncoder().encode(JSON.stringify(config, null, 2));
      response.writeHead(200, {
        'content-type': 'application/json; charset=utf-8',
        'content-length': body.length,
        'cache-control': 'no-store',
      });
      response.end(body);
      return;
    }
    if (pathname === '/package/nxa-i686-linux-musl') {
      response.writeHead(200, {
        'content-type': 'application/octet-stream',
        'content-length': packageBytes.length,
        'cache-control': 'no-store',
      });
      response.end(packageBytes);
      return;
    }
    if (pathname.startsWith('/lib/vm/') || pathname.startsWith('/lib/bridge/') || pathname.startsWith('/lib/storage/')) {
      const kind = pathname.startsWith('/lib/vm/') ? 'vm' : pathname.startsWith('/lib/bridge/') ? 'bridge' : 'storage';
      const prefix = `/lib/${kind}/`;
      const name = pathname.slice(prefix.length);
      const modules = kind === 'vm' ? vmModules : kind === 'bridge' ? bridgeModules : storageModules;
      if (!modules.has(name)) {
        response.writeHead(404);
        response.end('not found');
        return;
      }
      const bytes = await fs.readFile(path.join(websiteDir, `lib/${kind}`, name));
      response.writeHead(200, {
        'content-type': 'text/javascript; charset=utf-8',
        'content-length': bytes.length,
        'cache-control': 'no-store',
      });
      response.end(bytes);
      return;
    }
    if (pathname === '/favicon.ico') {
      response.writeHead(204);
      response.end();
      return;
    }
    const route = fixedRoutes.get(pathname);
    if (!route) {
      response.writeHead(404);
      response.end('not found');
      return;
    }
    const bytes = await fs.readFile(route.file);
    response.writeHead(200, {
      'content-type': route.type,
      'content-length': bytes.length,
      'cache-control': 'no-store',
    });
    response.end(bytes);
  } catch (error) {
    response.writeHead(500);
    response.end(String(error));
  }
});
await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
const base = `http://127.0.0.1:${server.address().port}`;

const browser = await chromium.launch({ headless: true, executablePath: chromiumPath });
const context = await browser.newContext({ ignoreHTTPSErrors: true });
const page = await context.newPage();
page.setDefaultTimeout(timeout);
const pageErrors = [];
page.on('pageerror', (error) => pageErrors.push(error.stack || String(error)));

function eventText(events) {
  return events
    .filter((event) => event.kind === 'assistant-text')
    .map((event) => event.detail?.text ?? '')
    .join('');
}
function eventKinds(events) {
  return events.map((event) => `${event.kind}${event.terminal ? ':terminal' : ''}`);
}

function summarizeRun(run) {
  const terminal = run.terminal ?? null;
  const error = terminal?.detail?.error ?? null;
  return {
    run: run.run ?? null,
    completed: terminal?.kind === 'run-finished' && terminal?.detail?.outcome === 'completed',
    outcome: terminal?.detail?.outcome ?? null,
    error,
    text: eventText(run.events ?? []),
    terminal,
    timeout: Boolean(run.timeout),
  };
}

const started = Date.now();
let passed = false;
const result = { mode: liveFree ? 'live-free' : liveProbe ? 'live-probe' : 'fixture', flags: {} };
try {
  await page.goto(`${base}/`, { waitUntil: 'domcontentloaded' });
  await page.waitForFunction(() => window.__p3 && (window.__p3.ready || window.__p3.error), null, {
    timeout,
    polling: 100,
  });
  const boot = await page.evaluate(() => ({ ready: window.__p3.ready, error: window.__p3.error }));
  assert(boot.ready && !boot.error, `worker boot failed: ${JSON.stringify(boot)}`);
  result.workerReadyMs = Date.now() - started;
  console.log(`Worker VM ready after ${(result.workerReadyMs / 1000).toFixed(1)}s`);
  result.flags.workerReady = true;

  if (!liveMode) {
    const sessionResult = await page.evaluate(() => window.__p3.createSession('bridge', 'bridge'));
    assert(sessionResult.status === 201 && sessionResult.session, `create session failed: ${JSON.stringify(sessionResult)}`);
    result.flags.session = true;

    const hello = await page.evaluate((session) => window.__p3.run(session, 'BRIDGE_HELLO', { timeoutMs: 30000 }), sessionResult.session);
    assert(!hello.error && hello.terminal?.kind === 'run-finished', `hello run failed: ${JSON.stringify(hello).slice(0, 600)}`);
    assert(eventText(hello.events).includes('browser-bridge-ok'), `hello text missing: ${eventText(hello.events)}`);
    const helloRequests = fixture.requests.filter((entry) => entry.prompt.includes('BRIDGE_HELLO'));
    assert(helloRequests.length === 1, `hello POST count ${helloRequests.length}`);
    assert(helloRequests[0].authorization === 'Bearer fixture-bridge-key', `bridge auth ${helloRequests[0].authorization}`);
    assert(helloRequests[0].origin?.startsWith('http://127.0.0.1:'), `browser Origin missing: ${helloRequests[0].origin}`);
    assert(helloRequests[0].model === 'bridge-model' && helloRequests[0].stream === true, 'hello request shape');
    assert(fixture.preflights >= 1, 'no browser CORS preflight observed');
    result.flags.hello = true;
    console.log('Provider bridge: real guest Rust SSE request reached browser fetch');

    const tool = await page.evaluate((session) => window.__p3.run(session, 'BRIDGE_TOOL', { timeoutMs: 45000 }), sessionResult.session);
    assert(!tool.error && tool.terminal?.kind === 'run-finished', `tool run failed: ${JSON.stringify(tool).slice(0, 600)}`);
    const toolText = eventText(tool.events);
    assert(toolText.includes('browser-bridge-tool'), `tool result text: ${toolText}`);
    const toolRequests = fixture.requests.filter((entry) => entry.prompt.includes('BRIDGE_TOOL'));
    assert(toolRequests.length === 2 && toolRequests[0].hasToolMessage === false && toolRequests[1].hasToolMessage === true,
      `tool turn request sequence: ${JSON.stringify(toolRequests)}`);
    assert(tool.events.some((event) => event.kind === 'tool-started'), 'tool-started event missing');
    assert(tool.events.some((event) => event.kind === 'tool-finished'), 'tool-finished event missing');
    result.flags.tool = true;
    console.log('Provider bridge: host_exec tool call/result round trip passed');

    const slow = await page.evaluate((session) => window.__p3.run(session, 'BRIDGE_SLOW', {
      timeoutMs: 30000,
      cancelOnText: 'browser-slow-start',
    }), sessionResult.session);
    assert(slow.cancelSent && slow.cancelStatus === 200, `cancel not sent: ${JSON.stringify(slow).slice(0, 500)}`);
    assert(slow.terminal?.kind === 'run-finished', `slow terminal: ${JSON.stringify(slow.terminal)}`);
    assert(JSON.stringify(slow.terminal).toLowerCase().includes('cancel'), `slow not canceled: ${JSON.stringify(slow.terminal)}`);
    assert(fixture.requests.filter((entry) => entry.prompt.includes('BRIDGE_SLOW')).length === 1, 'slow POST duplicated');
    await sleep(250);
    assert(fixture.slowClosed, 'browser fetch was not aborted after guest cancellation');
    result.flags.cancel = true;
    console.log('Provider bridge: streaming cancellation aborted the browser fetch');

    const networkFail = await page.evaluate((session) => window.__p3.run(session, 'BRIDGE_NETWORK_FAIL', { timeoutMs: 30000 }), sessionResult.session);
    assert(!networkFail.error && networkFail.terminal?.kind === 'run-finished', `network failure run: ${JSON.stringify(networkFail).slice(0, 600)}`);
    assert(!eventText(networkFail.events).includes('browser-bridge-'), 'network failure produced assistant text');
    const networkRequests = fixture.requests.filter((entry) => entry.prompt.includes('BRIDGE_NETWORK_FAIL'));
    assert(
      networkRequests.length === 1,
      `failed fetch was replayed ${networkRequests.length} times: ${JSON.stringify(networkRequests)} events=${JSON.stringify(networkFail.events).slice(-600)}`,
    );
    result.flags.noDuplicateFailedFetch = true;

    const authFail = await page.evaluate((session) => window.__p3.run(session, 'BRIDGE_AUTH_FAIL', { timeoutMs: 30000 }), sessionResult.session);
    assert(!authFail.error && authFail.terminal?.kind === 'run-finished', `auth failure run: ${JSON.stringify(authFail).slice(0, 600)}`);
    assert(!eventText(authFail.events).includes('browser-bridge-'), 'auth failure produced assistant text');
    assert(fixture.requests.filter((entry) => entry.prompt.includes('BRIDGE_AUTH_FAIL')).length === 1, 'auth failure replayed');
    result.flags.authFailure = true;
    console.log('Provider bridge: failed fetch/auth errors terminal without duplicate POST');
    result.fixture = {
      preflights: fixture.preflights,
      chatRequests: fixture.requests.length,
      networkFailureAttempts: networkRequests.length,
      slowAborted: fixture.slowClosed,
    };
  } else {
    const catalog = await page.evaluate(() => window.__p3.catalog('@free'));
    result.catalog = {
      status: catalog.status,
      models: catalog.models,
      body: catalog.models ? null : catalog.body.slice(0, 300),
    };
    if (catalog.status === 200 && Array.isArray(catalog.models)) {
      result.flags.freeCatalog = catalog.models.length > 0;
      console.log(`Provider bridge live: Free catalog via browser: ${catalog.models.join(', ')}`);
    } else {
      console.log(`Provider bridge live: Free catalog unavailable (${catalog.status})`);
    }

    const candidates = liveModels.length > 0
      ? liveModels
      : (Array.isArray(catalog.models) ? catalog.models : []);
    if (candidates.length === 0) throw new Error('live probe found no Free model to test');
    result.live = {};
    result.liveOrder = candidates.slice(0, 8);
    let completedModel = null;
    for (const model of result.liveOrder) {
      const sessionResult = await page.evaluate((name) => window.__p3.createSession('@free', name), model);
      assert(sessionResult.status === 201 && sessionResult.session,
        `free session failed for ${model}: ${JSON.stringify(sessionResult)}`);
      const runStarted = Date.now();
      const run = await page.evaluate(
        (session) => window.__p3.run(session, 'Reply with one word: pong', { timeoutMs: 60000 }),
        sessionResult.session,
      );
      const summary = { ...summarizeRun(run), elapsedMs: Date.now() - runStarted };
      delete summary.terminal;
      result.live[model] = summary;
      if (summary.completed && summary.text.trim().length > 0) {
        result.flags.liveCompleted = true;
        if (completedModel === null) completedModel = model;
        console.log(`Provider bridge live: ${model} reply: ${summary.text.trim()}`);
      } else {
        assert(summary.outcome === 'failed' && summary.error,
          `${model} unexpected run: ${JSON.stringify(summary)}`);
        result.flags.liveFailed = true;
        console.log(`Provider bridge live: ${model} failed in browser: ${JSON.stringify(summary.error)}`);
      }
    }
    const selected = liveModels[0] ?? result.liveOrder[0];
    result.selectedModel = selected;
    if (liveFree) {
      assert(result.live[selected]?.completed && result.live[selected].text.trim().length > 0,
        `selected zero-key route did not complete: ${selected} ${JSON.stringify(result.live[selected])}`);
    }
    if (liveTool) {
      const toolModel = completedModel ?? selected;
      const toolSession = await page.evaluate((name) => window.__p3.createSession('@free', name), toolModel);
      assert(toolSession.status === 201 && toolSession.session,
        `live tool session failed: ${JSON.stringify(toolSession)}`);
      const toolStarted = Date.now();
      const toolRun = await page.evaluate(
        (session) => window.__p3.run(
          session,
          'Use the host_exec tool to run this exact command: /bin/sh -c "printf webvm-live-tool > /workspace/webvm-live-tool.txt && cat /workspace/webvm-live-tool.txt". Then reply with the command output only.',
          { timeoutMs: 90000 },
        ),
        toolSession.session,
      );
      const toolSummary = { ...summarizeRun(toolRun), elapsedMs: Date.now() - toolStarted };
      result.liveTool = {
        model: toolModel,
        ...toolSummary,
        toolStarted: (toolRun.events ?? []).some((event) => event.kind === 'tool-started'),
        toolFinished: (toolRun.events ?? []).some((event) => event.kind === 'tool-finished'),
      };
      delete result.liveTool.terminal;
      assert(toolSummary.completed, `live tool run failed: ${JSON.stringify(toolSummary).slice(0, 600)}`);
      assert(result.liveTool.toolStarted && result.liveTool.toolFinished, 'live model did not complete a tool call');
      assert(toolSummary.text.includes('webvm-live-tool'), `live tool output missing: ${toolSummary.text}`);
      result.flags.liveTool = true;
      console.log(`Provider bridge live: ${toolModel} host_exec tool round trip passed`);
    }
  }

  if (pageErrors.length > 0) throw new Error(`browser page errors: ${JSON.stringify(pageErrors)}`);
  result.totalMs = Date.now() - started;
  await fs.writeFile(path.join(outDir, 'result.json'), JSON.stringify(result, null, 2));
  console.log(`P3 provider bridge smoke passed in ${(result.totalMs / 1000).toFixed(1)}s`);
  passed = true;
} catch (error) {
  await fs.writeFile(path.join(outDir, 'failure.txt'), `${error.stack}\n${JSON.stringify(result, null, 2)}\n`);
  console.error('FAIL:', error.message);
  if (pageErrors.length) console.error('page errors:', pageErrors);
} finally {
  await browser.close();
  await new Promise((resolve) => server.close(resolve));
  if (fixtureServer) await new Promise((resolve) => fixtureServer.close(resolve));
}
process.exit(passed ? 0 : 1);
