#!/usr/bin/env node
// P1 browser feasibility and boot-installer check. Uses a caller-provided v86 installation and
// Playwright core so this script adds no website dependencies before P5.
// Everything asserted here comes from serial bytes produced by the real guest.

import http from 'node:http';
import crypto from 'node:crypto';
import fs from 'node:fs/promises';
import path from 'node:path';
import { createRequire } from 'node:module';
import { pathToFileURL } from 'node:url';
import { Decoder, installOverChannel } from './installer-protocol.mjs';

function option(name) {
  const index = process.argv.indexOf(`--${name}`);
  if (index < 0 || !process.argv[index + 1]) throw new Error(`missing --${name}`);
  return process.argv[index + 1];
}

const kernel = path.resolve(option('kernel'));
const initrd = path.resolve(option('initrd'));
const v86Dir = path.resolve(option('v86-dir'));
const firmwareDir = path.resolve(option('firmware-dir'));
const outDir = path.resolve(option('out-dir'));
const packagePath = path.resolve(option('package'));
const buildId = option('build-id');
const playwrightDir = path.resolve(option('playwright-dir'));
const chromiumPath = process.argv.includes('--chromium')
  ? path.resolve(process.argv[process.argv.indexOf('--chromium') + 1]) : undefined;
const timeout = Number(option('timeout'));
if (!Number.isFinite(timeout) || timeout <= 0) throw new Error('--timeout must be milliseconds');

const require = createRequire(import.meta.url);
const playwrightEntry = require.resolve('playwright-core', { paths: [playwrightDir] });
const playwright = await import(pathToFileURL(playwrightEntry).href);
const chromium = playwright.chromium ?? playwright.default?.chromium;
if (!chromium) throw new Error('playwright-core did not export chromium');

const routes = new Map([
  ['/', { file: null }],
  ['/v86/libv86.mjs', { file: path.join(v86Dir, 'build/libv86.mjs'), type: 'text/javascript' }],
  ['/v86/v86.wasm', { file: path.join(v86Dir, 'build/v86.wasm'), type: 'application/wasm' }],
  ['/firmware/seabios.bin', { file: path.join(firmwareDir, 'seabios.bin'), type: 'application/octet-stream' }],
  ['/firmware/vgabios.bin', { file: path.join(firmwareDir, 'vgabios.bin'), type: 'application/octet-stream' }],
  ['/image/bzImage', { file: kernel, type: 'application/octet-stream' }],
  ['/image/rootfs.cpio.gz', { file: initrd, type: 'application/octet-stream' }],
]);

const pageHtml = `<!doctype html>
<meta charset="utf-8"><title>P1 v86 spike</title>
<script type="module">
import { V86 } from '/v86/libv86.mjs';
window.__serialText = '';
window.__serialCount = 0;
window.__controlBytes = [];
window.__errors = [];
const append = (value) => {
  if (window.__serialText.length > 4_000_000) window.__serialText = window.__serialText.slice(-2_000_000);
  window.__serialText += value;
  // Answer the terminal cursor-position query used by BusyBox vi.
  if (window.__serialText.endsWith('\\x1b[6n')) {
    queueMicrotask(() => window.__vm.serial0_send('\\x1b[1;1R'));
  }
};
addEventListener('unhandledrejection', (event) => window.__errors.push(event.reason?.stack || String(event.reason)));
addEventListener('error', (event) => window.__errors.push(event.error?.stack || event.message));
try {
  const vm = new V86({
    wasm_path: '/v86/v86.wasm',
    bios: { url: '/firmware/seabios.bin' },
    vga_bios: { url: '/firmware/vgabios.bin' },
    bzimage: { url: '/image/bzImage' },
    initrd: { url: '/image/rootfs.cpio.gz' },
    cmdline: 'console=ttyS0,115200 rdinit=/init panic=-1',
    memory_size: 128 * 1024 * 1024,
    vga_memory_size: 2 * 1024 * 1024,
    autostart: true,
    serial_console: { type: 'none' },
    virtio_console: { type: 'none' },
  });
  window.__vm = vm;
  vm.add_listener('serial0-output-byte', (byte) => {
    window.__serialCount += 1;
    append(String.fromCharCode(byte));
  });
  vm.add_listener('virtio-console0-output-bytes', (bytes) => {
    const data = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
    for (const byte of data) window.__controlBytes.push(byte);
    if (window.__controlBytes.length > 2_000_000) {
      window.__errors.push('virtio control inbox overflow');
      window.__controlBytes.length = 0;
    }
  });
} catch (error) {
  window.__errors.push(error?.stack || String(error));
  append('P1_INIT_ERROR ' + String(error) + '\\n');
}
</script>`;

const server = http.createServer(async (request, response) => {
  try {
    const pathname = new URL(request.url, 'http://localhost').pathname;
    if (pathname === '/') {
      response.writeHead(200, { 'content-type': 'text/html; charset=utf-8' });
      response.end(pageHtml);
      return;
    }
    if (pathname === '/favicon.ico') { response.writeHead(204); response.end(); return; }
    const route = routes.get(pathname);
    if (!route) { response.writeHead(404); response.end('not found'); return; }
    const bytes = await fs.readFile(route.file);
    response.writeHead(200, { 'content-type': route.type, 'content-length': bytes.length });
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
const errors = [];
page.on('pageerror', (error) => errors.push(error.stack || String(error)));
page.on('console', (message) => {
  if (message.type() === 'error' || message.text().startsWith('[v86]')) errors.push(message.text());
});
const serial = () => page.evaluate(() => window.__serialText);

async function send(text) {
  await page.evaluate((value) => window.__vm.serial0_send(value), text);
}
async function waitFor(needle, since = 0, waitMs = timeout) {
  await page.waitForFunction(
    ({ value, from }) => window.__serialText.indexOf(value, from) !== -1,
    { value: needle, from: since },
    { timeout: waitMs, polling: 100 },
  );
}
async function command(text, marker, waitMs = timeout) {
  const since = (await serial()).length;
  await send(`${text}\r`);
  await waitFor(marker, since, waitMs);
  return (await serial()).slice(since);
}

const packageBytes = new Uint8Array(await fs.readFile(packagePath));
const packageDigest = new Uint8Array(crypto.createHash('sha256').update(packageBytes).digest());
const controlDecoder = new Decoder();
let controlFrames = [];
let controlError = null;

async function sendControl(bytes) {
  await page.evaluate(
    (values) => window.__vm.bus.send('virtio-console0-input-bytes', Uint8Array.from(values)),
    Array.from(bytes),
  );
}
async function readControlFrame(waitMs) {
  const deadline = Date.now() + waitMs;
  for (;;) {
    if (controlFrames.length > 0) return controlFrames.shift();
    if (controlError) throw controlError;
    const incoming = await page.evaluate(() => {
      const bytes = window.__controlBytes;
      window.__controlBytes = [];
      return bytes;
    });
    if (incoming.length > 0) {
      try {
        controlFrames.push(...controlDecoder.feed(Uint8Array.from(incoming)));
      } catch (error) {
        controlError = error;
        throw error;
      }
      if (controlFrames.length > 0) return controlFrames.shift();
    }
    if (Date.now() >= deadline) throw new Error('timed out waiting for installer control frame');
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
}

const started = Date.now();
let passed = false;
try {
  await page.goto(base, { waitUntil: 'domcontentloaded' });
  const install = await installOverChannel({
    send: sendControl,
    readFrame: readControlFrame,
    packageBytes,
    buildId,
    digest: packageDigest,
    timeoutMs: timeout,
  });
  const installMs = Date.now() - started;
  console.log(`v86 installer accepted ${install.bytes} bytes after ${(installMs / 1000).toFixed(1)}s`);
  await waitFor('NXA_WEBVM_READY installed', 0, timeout);
  const bootMs = Date.now() - started;
  console.log(`v86 boot marker after ${(bootMs / 1000).toFixed(1)}s`);
  await waitFor('~ # ', 0, 15000);

  const promptCount = async () => (await serial()).split('~ # ').length;
  const beforeStty = await promptCount();
  await send('stty -echo rows 24 cols 80\r');
  await page.waitForFunction(
    (count) => window.__serialText.split('~ # ').length > count,
    beforeStty,
    { timeout: 5000, polling: 100 },
  );
  await command('echo P0_SHELL_READY', 'P0_SHELL_READY');

  const cli = await command('uname -m; nxa -V; nxa --help | head -1; echo P0_CLI_DONE', 'P0_CLI_DONE');
  if (!cli.includes('i686') || !cli.includes('nxa 0.5.1-beta.2') || !cli.includes('Usage: nxa')) {
    throw new Error('CLI assertion failed: ' + cli.slice(-1000));
  }
  console.log('CLI: i686 nxa version and help passed');

  await command("printf 'alpha\\n' > /workspace/vi.txt; echo P0_FILE_READY", 'P0_FILE_READY');
  const sinceVi = (await serial()).length;
  await send('vi /workspace/vi.txt\r');
  await waitFor('vi.txt', sinceVi, 15000);
  await new Promise((resolve) => setTimeout(resolve, 300));
  for (const keys of ['i', 'vi-works', '\x1b', ':wq\r']) {
    await send(keys);
    await new Promise((resolve) => setTimeout(resolve, 300));
  }
  const vi = await command('cat /workspace/vi.txt; echo P0_VI_DONE', 'P0_VI_DONE');
  if (!vi.includes('vi-works') || !vi.includes('alpha')) throw new Error('vi assertion failed: ' + vi.slice(-1000));
  console.log('vi: inserted and saved text through the actual TUI');

  const token = 'ab'.repeat(32);
  await command(`export NXA_TOKEN=${token}; echo P0_TOKEN_SET`, 'P0_TOKEN_SET');
  const serverLog = await command(
    '(cd /workspace && nxa server --port 0 --tools fake >/tmp/server.log 2>&1) & sleep 2; cat /tmp/server.log; echo P0_SERVER_LOG',
    'P0_SERVER_LOG',
  );
  const portMatch = serverLog.match(/127\.0\.0\.1:(\d+)/);
  if (!portMatch) throw new Error('server port missing: ' + serverLog.slice(-1500));
  const port = portMatch[1];
  const health = await command(
    `wget -qO- http://127.0.0.1:${port}/health; echo; echo P0_HEALTH_DONE`, 'P0_HEALTH_DONE',
  );
  if (!health.replace(/\s/g, '').includes('"status":"ok"')) throw new Error('health failed: ' + health.slice(-1000));
  const web = await command(
    `wget -qO /tmp/web.html http://127.0.0.1:${port}/ && wc -c /tmp/web.html; echo P0_WEB_DONE`, 'P0_WEB_DONE',
  );
  const pageBytes = web.match(/(\d+)\s+\/tmp\/web\.html/);
  if (!pageBytes || Number(pageBytes[1]) < 1000) throw new Error('web assertion failed: ' + web.slice(-1000));
  console.log(`Web: server on ${port}, health ok, embedded page ${pageBytes[1]} bytes`);

  const bwrapCheck = await command('test -x /usr/bin/bwrap && bwrap --version; echo P1_BWRAP_DONE', 'P1_BWRAP_DONE');
  if (!bwrapCheck.includes('bubblewrap')) throw new Error('bwrap missing: ' + bwrapCheck.slice(-1000));
  const bwrap = 'bwrap --die-with-parent --new-session --unshare-all --proc /proc --dev /dev '
    + '--ro-bind / / --bind /workspace /workspace --tmpfs /tmp --chdir /workspace';
  const bwrapWrite = await command(
    `${bwrap} /bin/sh -c 'echo sandbox > /workspace/sandbox.txt; echo private > /tmp/bwrap-tmp.txt; test -f /tmp/bwrap-tmp.txt && echo BWRAP_WRITE_OK'; echo P1_BWRAP_WRITE_DONE`,
    'P1_BWRAP_WRITE_DONE',
  );
  if (!bwrapWrite.includes('BWRAP_WRITE_OK')) throw new Error('bwrap write failed: ' + bwrapWrite.slice(-1000));
  const bwrapTmp = await command(
    'test ! -e /tmp/bwrap-tmp.txt && echo BWRAP_TMP_PRIVATE_OK; echo P1_BWRAP_TMP_DONE',
    'P1_BWRAP_TMP_DONE',
  );
  if (!bwrapTmp.includes('BWRAP_TMP_PRIVATE_OK')) throw new Error('bwrap private tmp failed: ' + bwrapTmp.slice(-1000));
  const bwrapRo = await command(
    `${bwrap} /bin/sh -c 'touch /etc/nxa-denied 2>/dev/null; test ! -e /etc/nxa-denied && echo BWRAP_RO_OK'; echo P1_BWRAP_RO_DONE`,
    'P1_BWRAP_RO_DONE',
  );
  if (!bwrapRo.includes('BWRAP_RO_OK')) throw new Error('bwrap ro failed: ' + bwrapRo.slice(-1000));
  const bwrapNet = await command(
    `${bwrap} /bin/sh -c 'wget -T 1 -qO- http://127.0.0.1:${port}/health >/dev/null 2>&1; test $? -ne 0 && echo BWRAP_NET_DENIED_OK'; echo P1_BWRAP_NET_DONE`,
    'P1_BWRAP_NET_DONE',
  );
  if (!bwrapNet.includes('BWRAP_NET_DENIED_OK')) throw new Error('bwrap net isolation failed: ' + bwrapNet.slice(-1000));
  const bwrapShared = await command(
    "bwrap --die-with-parent --new-session --unshare-all --share-net --proc /proc --dev /dev --ro-bind / / "
      + `/bin/sh -c 'wget -qO- http://127.0.0.1:${port}/health' | grep -q '"status":"ok"' && echo BWRAP_SHARED_NET_OK; echo P1_BWRAP_SHARED_DONE`,
    'P1_BWRAP_SHARED_DONE',
  );
  if (!bwrapShared.includes('BWRAP_SHARED_NET_OK')) throw new Error('bwrap shared net failed: ' + bwrapShared.slice(-1000));
  const bwrapTeardown = await command(
    `(${bwrap} /bin/sh -c 'sleep 29 & wait' & child=$!; sleep 1; kill -TERM "$child" 2>/dev/null; sleep 1; `
      + "if ps | grep -q '[s]leep 29'; then echo BWRAP_TEARDOWN_FAIL; else echo BWRAP_TEARDOWN_OK; fi); echo P1_BWRAP_TEARDOWN_DONE",
    'P1_BWRAP_TEARDOWN_DONE',
  );
  if (!bwrapTeardown.includes('BWRAP_TEARDOWN_OK')) throw new Error('bwrap teardown failed: ' + bwrapTeardown.slice(-1000));
  console.log('Sandbox: bubblewrap userns/mount/tmp/net/teardown isolation checks passed');

  const sinceTui = (await serial()).length;
  await send('nxa tui\r');
  await new Promise((resolve) => setTimeout(resolve, 2000));
  await page.waitForFunction(
    (from) => window.__serialText.length - from > 100 && window.__serialText.slice(from).includes('\x1b['),
    sinceTui,
    { timeout: 15000, polling: 100 },
  );
  const tuiBytes = (await serial()).length - sinceTui;
  // Dismiss the onboarding dialog first; repeated Ctrl-C is the deliberate
  // main-screen quit path and must return to the shell before assertions.
  for (let i = 0; i < 3; i += 1) {
    await send('\x03');
    await new Promise((resolve) => setTimeout(resolve, 400));
  }
  await waitFor('~ # ', sinceTui, 15000);
  await command('echo P0_TUI_RETURNED', 'P0_TUI_RETURNED', 15000);
  console.log(`TUI: rendered ${tuiBytes} serial bytes and returned to shell`);

  const finalSerial = await serial();
  const pageErrors = await page.evaluate(() => window.__errors);
  if (pageErrors.length || errors.length) throw new Error('browser errors: ' + JSON.stringify([pageErrors, errors]));
  await fs.writeFile(path.join(outDir, 'serial.log'), finalSerial);
  await fs.writeFile(path.join(outDir, 'result.json'), JSON.stringify({
    installMs, bootMs, totalMs: Date.now() - started, installerBytes: install.bytes,
    installerSha256: install.digestHex, vi: true, cli: true, web: true, tui: true,
    bubblewrapProfileA: true, pageBytes: Number(pageBytes[1]),
  }, null, 2));
  console.log(`P1 v86 browser smoke passed in ${((Date.now() - started) / 1000).toFixed(1)}s`);
  passed = true;
} catch (error) {
  const text = await serial().catch(() => '');
  await fs.writeFile(path.join(outDir, 'serial.log'), text);
  await fs.writeFile(path.join(outDir, 'failure.txt'), `${error.stack}\n\n${text.slice(-5000)}\n`);
  console.error('FAIL:', error.message);
  if (errors.length) console.error('browser errors:', errors);
} finally {
  await browser.close();
  await new Promise((resolve) => server.close(resolve));
}
process.exit(passed ? 0 : 1);
