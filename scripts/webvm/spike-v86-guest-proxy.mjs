#!/usr/bin/env node
// Browser Worker/MessageChannel + controlled guest-port proxy + isolated
// sandboxed display smoke test. Requires the caller-provided v86 package,
// firmware, Chromium and fixture/production guest rootfs.

import crypto from 'node:crypto';
import fs from 'node:fs/promises';
import http from 'node:http';
import path from 'node:path';
import { createRequire } from 'node:module';
import { pathToFileURL } from 'node:url';

function option(name) {
  const index = process.argv.indexOf(`--${name}`);
  if (index < 0 || !process.argv[index + 1]) throw new Error(`missing --${name}`);
  return process.argv[index + 1];
}

function assert(condition, message) {
  if (!condition) throw new Error(message);
}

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
const chromiumPath = process.argv.includes('--chromium')
  ? path.resolve(process.argv[process.argv.indexOf('--chromium') + 1]) : undefined;
const timeout = Number(option('timeout'));
const withGuestPort = process.argv.includes('--with-guest-port');
if (!Number.isFinite(timeout) || timeout <= 0) throw new Error('--timeout must be milliseconds');

const require = createRequire(import.meta.url);
const playwrightEntry = require.resolve('playwright-core', { paths: [playwrightDir] });
const playwright = await import(pathToFileURL(playwrightEntry).href);
const chromium = playwright.chromium ?? playwright.default?.chromium;
if (!chromium) throw new Error('playwright-core did not export chromium');

const packageBytes = await fs.readFile(packagePath);
const packageSha256 = crypto.createHash('sha256').update(packageBytes).digest('hex');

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
  allowedPorts: withGuestPort ? [18080, 18081] : [],
  installTimeoutMs: 90000,
  bootTimeoutMs: 60000,
};

const vmModules = new Set([
  'worker.js',
  'client.js',
  'sandbox.js',
  'guest-channels.js',
  'installer-protocol.js',
  'guest-port-limits.js',
  'provider-bridge-host.js',
  'provider-bridge-protocol.js',
]);
const bridgeModules = new Set(['direct.js', 'offline.js', 'protocol.js', 'index.js', 'relay.js']);
const storageModules = new Set(['checkpoint-store.js']);

const fixedRoutes = new Map([
  ['/demo/', { file: path.join(websiteDir, 'demo/index.html'), type: 'text/html; charset=utf-8' }],
  ['/demo/index.html', { file: path.join(websiteDir, 'demo/index.html'), type: 'text/html; charset=utf-8' }],
  ['/demo/shell.js', { file: path.join(websiteDir, 'demo/shell.js'), type: 'text/javascript; charset=utf-8' }],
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

await fs.mkdir(outDir, { recursive: true });
const browser = await chromium.launch({ headless: true, executablePath: chromiumPath });
const page = await browser.newPage();
page.setDefaultTimeout(timeout);
const pageErrors = [];
page.on('pageerror', (error) => pageErrors.push(error.stack || String(error)));
page.on('console', (message) => {
  if (message.type() === 'error' || message.text().startsWith('[v86]')) pageErrors.push(message.text());
});

const flags = {};
const started = Date.now();
let passed = false;
try {
  await page.goto(`${base}/demo/?config=/webvm/config.json&test=1`, { waitUntil: 'domcontentloaded' });
  const boot = await page.evaluate(() => window.__nxaDemoBootPromise);
  assert(boot && !boot.failed, `demo shell boot failed: ${JSON.stringify(boot)}`);
  const ready = await page.evaluate(async (waitMs) => {
    try {
      await window.__nxaDemo.waitReady(waitMs);
      return { ok: true };
    } catch (error) {
      return { ok: false, error: error instanceof Error ? error.message : String(error) };
    }
  }, timeout);
  assert(ready.ok, `guest worker not ready: ${ready.error}`);
  const workerReadyMs = Date.now() - started;
  console.log(`Worker VM ready after ${(workerReadyMs / 1000).toFixed(1)}s`);
  flags.workerReady = true;

  async function demoRequest(request) {
    return page.evaluate(async (req) => {
      try {
        return { ok: true, ...(await window.__nxaDemo.request(req)) };
      } catch (error) {
        return { ok: false, error: error instanceof Error ? error.message : String(error) };
      }
    }, request);
  }
  async function demoCall(method, ...args) {
    return page.evaluate(async ({ name, values }) => {
      try {
        return { ok: true, value: await window.__nxaDemo[name](...values) };
      } catch (error) {
        return { ok: false, error: error instanceof Error ? error.message : String(error) };
      }
    }, { name: method, values: args });
  }

  // Managed nxa target preserves bearer auth injection, origin checks and native
  // framing headers through the Worker/MessageChannel path.
  const nxaPage = await demoRequest({ method: 'GET', path: '/' });
  assert(nxaPage.ok && nxaPage.status === 200, `nxa page failed: ${JSON.stringify(nxaPage).slice(0, 300)}`);
  assert(nxaPage.headers['x-frame-options']?.toUpperCase() === 'DENY', 'nxa X-Frame-Options not preserved');
  assert(nxaPage.headers['content-security-policy']?.includes("frame-ancestors 'none'"), 'nxa CSP not preserved');
  assert(nxaPage.bodyLength > 1000, 'nxa page too small');
  flags.nxaNativeHeaders = true;

  const nxaConfig = await demoRequest({ method: 'GET', path: '/config' });
  assert(nxaConfig.ok && nxaConfig.status === 200, `nxa config failed: ${JSON.stringify(nxaConfig).slice(0, 300)}`);
  assert(typeof JSON.parse(nxaConfig.bodyText) === 'object', 'nxa config not JSON');
  const nxaDenied = await demoRequest({
    method: 'GET', path: '/config', headers: { Origin: 'http://evil.example' },
  });
  assert(nxaDenied.ok && nxaDenied.status === 403, `nxa origin check failed: ${JSON.stringify(nxaDenied)}`);
  const nxaSpoof = await demoRequest({
    method: 'GET', path: '/config', headers: { Authorization: `Bearer ${'00'.repeat(32)}` },
  });
  assert(nxaSpoof.ok && nxaSpoof.status === 200, `nxa auth rewrite failed: ${JSON.stringify(nxaSpoof)}`);
  flags.nxaAuthPreserved = true;
  console.log('Worker guest proxy: native nxa headers, origin and bearer auth preserved');

  const forbiddenHeader = await demoRequest({
    method: 'GET', path: '/health', headers: { Host: 'evil.test' },
  });
  assert(!forbiddenHeader.ok && forbiddenHeader.error.includes('forbidden header: host'), `host header accepted: ${JSON.stringify(forbiddenHeader)}`);
  const oversize = await demoRequest({
    method: 'POST', path: '/sessions', body: 'A'.repeat(70000), headers: { 'Content-Type': 'application/json' },
  });
  assert(!oversize.ok && oversize.error.includes('request too large'), `oversize request accepted: ${JSON.stringify(oversize)}`);
  flags.hostLimits = true;

  const nativeRender = await demoCall('renderPath', null, '/');
  assert(nativeRender.ok && nativeRender.value.blocked === true && nativeRender.value.rendered === false,
    `nxa response was not framing-blocked: ${JSON.stringify(nativeRender)}`);
  const nativeNotice = await page.evaluate(() => ({
    frames: document.querySelectorAll('#guest-frame').length,
    text: document.querySelector('#output')?.textContent || '',
  }));
  assert(nativeNotice.frames === 0 && nativeNotice.text.includes('forbids framing'), `native framing guard failed: ${JSON.stringify(nativeNotice)}`);
  flags.nativeHeadersBlockInSandbox = true;

  if (!withGuestPort) {
    const denied = await demoRequest({ port: 18080, method: 'GET', path: '/hello' });
    assert(!denied.ok && denied.error.includes('guest port not allowed'), `production allowlist failed: ${JSON.stringify(denied)}`);
    flags.productionPortDenied = true;
    console.log('Worker guest proxy: production allowlist denies port 18080');
  } else {
    const hello = await demoRequest({ port: 18080, method: 'GET', path: '/hello' });
    assert(hello.ok && hello.status === 200 && hello.bodyText.includes('guest-hello'), `guest hello failed: ${JSON.stringify(hello).slice(0, 300)}`);
    flags.guestPortProxy = true;

    const auth = await demoRequest({
      port: 18080, method: 'GET', path: '/auth', headers: { Authorization: 'Bearer guest-secret' },
    });
    assert(auth.ok && auth.status === 200 && auth.bodyText.includes('authorization=Bearer guest-secret')
      && auth.bodyText.includes('host=127.0.0.1:18080'), `guest auth not preserved: ${auth.bodyText}`);
    const noAuth = await demoRequest({ port: 18080, method: 'GET', path: '/auth' });
    assert(noAuth.ok && noAuth.bodyText.includes('authorization=\n') && !noAuth.bodyText.includes('authorization=Bearer'),
      `nxa token leaked to guest port: ${noAuth.bodyText}`);
    const post = await demoRequest({
      port: 18080, method: 'POST', path: '/auth', body: 'hello-body',
      headers: { Authorization: 'Bearer guest-secret', 'Content-Type': 'text/plain' },
    });
    assert(post.ok && post.status === 200 && post.bodyText.includes('method=POST') && post.bodyText.includes('body=hello-body'),
      `guest POST failed: ${post.bodyText}`);
    flags.guestAuthPreserved = true;

    const guestDenied = await demoRequest({ port: 18081, method: 'GET', path: '/hello' });
    assert(!guestDenied.ok && guestDenied.error.includes('guest port not allowed'), `guest allowlist failed: ${JSON.stringify(guestDenied)}`);
    const badMethod = await demoRequest({ port: 18080, method: 'DELETE', path: '/hello' });
    assert(!badMethod.ok && badMethod.error.includes('method not allowed'), `guest method limit failed: ${JSON.stringify(badMethod)}`);
    const tooBig = await demoRequest({ port: 18080, method: 'GET', path: '/big' });
    assert(!tooBig.ok && tooBig.error.includes('response too large'), `guest response limit failed: ${JSON.stringify(tooBig).slice(0, 300)}`);
    flags.guestAllowlistAndMethods = true;
    flags.responseLimit = true;

    const sse = await demoCall('streamSummary', { port: 18080, method: 'GET', path: '/sse' });
    assert(sse.ok && sse.value.status === 200 && sse.value.text.includes('"seq":1') && sse.value.text.includes('[DONE]'),
      `guest SSE failed: ${JSON.stringify(sse)}`);
    flags.sse = true;
    const cancelled = await demoCall('streamSummary', { port: 18080, method: 'GET', path: '/hold' }, { cancelAfterFirst: true });
    assert(cancelled.ok && cancelled.value.status === 200 && cancelled.value.cancelled === true,
      `guest stream cancel failed: ${JSON.stringify(cancelled)}`);
    flags.cancel = true;
    const concurrency = await demoCall('concurrentHoldTest', 18080);
    assert(concurrency.ok && concurrency.value.opened === 4
      && concurrency.value.fifthError.includes('too many guest streams')
      && concurrency.value.afterStatus === 200 && concurrency.value.afterText.includes('guest-hello'),
      `guest concurrency failed: ${JSON.stringify(concurrency)}`);
    flags.concurrency = true;

    const forbid = await demoRequest({ port: 18080, method: 'GET', path: '/forbid' });
    assert(forbid.ok && forbid.status === 200 && forbid.headers['x-frame-options']?.toUpperCase() === 'DENY'
      && forbid.headers['content-security-policy']?.includes("frame-ancestors 'none'"), 'guest native headers missing');
    const forbidRender = await demoCall('renderPath', 18080, '/forbid');
    assert(forbidRender.ok && forbidRender.value.blocked === true && forbidRender.value.rendered === false,
      `forbid frame rendered: ${JSON.stringify(forbidRender)}`);
    flags.guestBlockedFrameHeaders = true;

    const helloRender = await demoCall('renderPath', 18080, '/hello');
    assert(helloRender.ok && helloRender.value.rendered === true && helloRender.value.blocked === false,
      `guest HTML render failed: ${JSON.stringify(helloRender)}`);
    const dom = await page.evaluate(() => {
      const iframe = document.querySelector('#guest-frame');
      return {
        exists: Boolean(iframe),
        sandbox: iframe?.getAttribute('sandbox') ?? null,
        referrerpolicy: iframe?.getAttribute('referrerpolicy') ?? null,
        srcdoc: iframe?.srcdoc ?? '',
        parentGuestElement: Boolean(document.querySelector('#guest-ok')),
        parentPwned: document.body.getAttribute('data-guest-pwned'),
      };
    });
    assert(dom.exists && dom.sandbox === 'allow-scripts' && dom.referrerpolicy === 'no-referrer',
      `sandbox attributes wrong: ${JSON.stringify(dom)}`);
    assert(!dom.sandbox.includes('allow-same-origin'), 'sandbox allows same-origin');
    assert(dom.srcdoc.includes('Content-Security-Policy'), 'sandbox CSP missing');
    assert(dom.parentGuestElement === false && dom.parentPwned === null, `guest HTML escaped into parent: ${JSON.stringify(dom)}`);
    let guestFrame = null;
    for (let attempt = 0; attempt < 50 && !guestFrame; attempt += 1) {
      guestFrame = page.frames().find((frame) => frame !== page.mainFrame() && frame.url() === 'about:srcdoc');
      if (!guestFrame) await sleep(100);
    }
    assert(guestFrame, 'sandboxed guest frame not found');
    await guestFrame.waitForFunction(() => document.documentElement.dataset.script === 'ran', null, { timeout: 5000 });
    const frameInfo = await guestFrame.evaluate(() => ({
      script: document.documentElement.dataset.script,
      origin: document.documentElement.dataset.origin,
      text: document.querySelector('#guest-ok')?.textContent,
    }));
    assert(frameInfo.script === 'ran' && frameInfo.origin === 'null' && frameInfo.text === 'guest-hello',
      `guest script isolation wrong: ${JSON.stringify(frameInfo)}`);
    flags.sandboxedHtml = true;
    console.log('Worker guest proxy: allowlist, auth, SSE, cancel, concurrency and isolated sandbox passed');
  }

  if (pageErrors.length > 0) {
    throw new Error(`browser errors: ${JSON.stringify(pageErrors)}`);
  }
  await fs.writeFile(path.join(outDir, 'result.json'), JSON.stringify({
    mode: withGuestPort ? 'fixture' : 'production',
    workerReadyMs,
    totalMs: Date.now() - started,
    flags,
  }, null, 2));
  console.log(`P3 guest-port proxy Worker smoke passed in ${((Date.now() - started) / 1000).toFixed(1)}s`);
  passed = true;
} catch (error) {
  await fs.writeFile(path.join(outDir, 'failure.txt'), `${error.stack}\n`);
  console.error('FAIL:', error.message);
  if (pageErrors.length) console.error('browser errors:', pageErrors);
} finally {
  await browser.close();
  await new Promise((resolve) => server.close(resolve));
}
process.exit(passed ? 0 : 1);
