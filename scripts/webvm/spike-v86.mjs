#!/usr/bin/env node
// P1/P2 browser feasibility, installer, PTY and Web channel checks. Uses a
// caller-provided v86 installation and Playwright core so this script adds no
// website dependencies before P5. Everything asserted here comes from bytes
// produced by the real guest.

import http from 'node:http';
import crypto from 'node:crypto';
import fs from 'node:fs/promises';
import path from 'node:path';
import { createRequire } from 'node:module';
import { pathToFileURL } from 'node:url';
import { Decoder, installOverChannel } from './installer-protocol.mjs';
import { PtyChannel, WebChannel, decodeText } from './guest-channels.mjs';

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
const v86Dir = path.resolve(option('v86-dir'));
const firmwareDir = path.resolve(option('firmware-dir'));
const outDir = path.resolve(option('out-dir'));
const packagePath = path.resolve(option('package'));
const buildId = option('build-id');
const playwrightDir = path.resolve(option('playwright-dir'));
const chromiumPath = process.argv.includes('--chromium')
  ? path.resolve(process.argv[process.argv.indexOf('--chromium') + 1]) : undefined;
const timeout = Number(option('timeout'));
const withMock = process.argv.includes('--with-mock');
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
<meta charset="utf-8"><title>P1/P2 v86 spike</title>
<script type="module">
import { V86 } from '/v86/libv86.mjs';
window.__serialText = '';
window.__serialCount = 0;
window.__controlBytes = [];
window.__portQueues = {1: [], 2: [], 3: []};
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
  for (const port of [1, 2, 3]) {
    vm.add_listener('virtio-console' + port + '-output-bytes', (bytes) => {
      const data = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
      const queue = window.__portQueues[port];
      if (queue.length > 4_000_000) {
        window.__errors.push('virtio channel ' + port + ' inbox overflow');
        queue.length = 0;
      }
      for (const byte of data) queue.push(byte);
    });
  }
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

let pumpRunning = false;
let pumpPromise = null;
let pumpError = null;
const portClients = new Map();

async function startPortPump() {
  pumpRunning = true;
  pumpPromise = (async () => {
    while (pumpRunning) {
      const incoming = await page.evaluate(() => {
        const queues = window.__portQueues;
        window.__portQueues = { 1: [], 2: [], 3: [] };
        return queues;
      });
      for (const port of [1, 2, 3]) {
        const bytes = incoming?.[port];
        if (bytes && bytes.length > 0) portClients.get(port)?.feed(Uint8Array.from(bytes));
      }
      await sleep(5);
    }
  })().catch((error) => {
    pumpError = error;
  });
}

function rawSend(port) {
  return async (frame) => {
    const values = Array.from(frame);
    await page.evaluate(({ port, values }) => {
      window.__vm.bus.send('virtio-console' + port + '-input-bytes', Uint8Array.from(values));
    }, { port, values });
  };
}

async function exerciseMockProvider(shell, web) {
  await shell.line('nxa-mock-model 9999 >/tmp/mock.log 2>&1 &');
  await sleep(400);
  await shell.line('echo MOCK_"UP"');
  await shell.waitFor('MOCK_UP', 5000);
  const sessionResponse = await web.request(
    'POST',
    '/sessions',
    '{"provider":"mock","model":"mock"}' + ' '.repeat(9000),
    { 'Content-Type': 'application/json' },
    30000,
  );
  assert(sessionResponse.status === 201, `create session failed: ${sessionResponse.status} ${decodeText(sessionResponse.body).slice(0, 300)}`);
  const session = JSON.parse(decodeText(sessionResponse.body)).session;

  const runStart = async (prompt, { retryBusy = false } = {}) => {
    const deadline = Date.now() + 10000;
    for (;;) {
      const response = await web.request(
        'POST',
        `/sessions/${session}/runs`,
        JSON.stringify({ input: prompt }),
        { 'Content-Type': 'application/json' },
        30000,
      );
      if (response.status === 201) return JSON.parse(decodeText(response.body)).run;
      if (!retryBusy || response.status !== 409 || !decodeText(response.body).includes('"busy"')) {
        assert(false, `run start failed: ${response.status} ${decodeText(response.body).slice(0, 300)}`);
      }
      if (Date.now() >= deadline) throw new Error('run start remained busy');
      await sleep(200);
    }
  };

  const collectEvents = async (runId, timeoutMs = 30000) => {
    const stream = await web.openStream('GET', `/sessions/${session}/runs/${runId}/events`);
    const status = await stream.status(15000);
    assert(status === 200, `events status ${status}`);
    const events = [];
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
      const event = await stream.readSseEvent(Math.max(1, deadline - Date.now()));
      if (event === null) break;
      events.push(event);
      if (event.kind === 'approval-required') {
        const detail = event.detail ?? {};
        const reply = await web.request(
          'POST',
          `/sessions/${session}/runs/${runId}/approve`,
          JSON.stringify({ approval: detail.approval, call: detail.call }),
          { 'Content-Type': 'application/json' },
          20000,
        );
        assert(reply.status === 200 && JSON.parse(decodeText(reply.body)).reply === 'accepted', 'approval failed');
      }
      if (event.terminal === true) return events;
    }
    throw new Error('run did not reach terminal event: ' + JSON.stringify(events.slice(-3)));
  };

  const toolEvents = await collectEvents(await runStart('MOCK_TOOL'));
  assert(toolEvents.some((event) => event.terminal === true), 'MOCK_TOOL no terminal event');
  await shell.line('cat /workspace/host-exec.txt; echo TOOL_FILE_"DONE"');
  await shell.waitFor('TOOL_FILE_DONE', 10000);
  assert(
    decodeText(shell.buffer).includes('host-exec-ok'),
    'host_exec file was not written: '
      + JSON.stringify(toolEvents.filter((event) => String(event.kind).startsWith('tool')))
      + ' tail=' + decodeText(shell.buffer).slice(-400),
  );
  console.log('P2 Web run: model-driven host_exec executed inside guest sandbox');

  const readEvents = await collectEvents(await runStart('MOCK_READ pty.txt'));
  assert(
    JSON.stringify(readEvents).includes('nxa-read: pty-works'),
    'host_read did not see vi file: ' + JSON.stringify(readEvents.filter((event) => String(event.kind).startsWith('tool') || String(event.kind).startsWith('assistant'))),
  );
  console.log('P2 Web run: nxa host_read saw the file edited in the Shell PTY');

  const slowRun = await runStart('MOCK_SLOW');
  const slowStream = await web.openStream('GET', `/sessions/${session}/runs/${slowRun}/events`);
  assert(await slowStream.status(15000) === 200, 'slow events status failed');
  let seen = '';
  const deadline = Date.now() + 30000;
  while (Date.now() < deadline) {
    const event = await slowStream.readSseEvent(Math.max(1, deadline - Date.now()));
    if (event === null) break;
    seen += JSON.stringify(event);
    if (seen.includes('mock slow start')) break;
  }
  assert(seen.includes('mock slow start'), 'slow text delta not streamed');
  const cancelReply = await web.request(
    'POST',
    `/sessions/${session}/runs/${slowRun}/cancel`,
    '{}',
    { 'Content-Type': 'application/json' },
    20000,
  );
  assert(cancelReply.status === 200, `cancel status ${cancelReply.status}`);
  let terminal = null;
  while (Date.now() < deadline) {
    const event = await slowStream.readSseEvent(Math.max(1, deadline - Date.now()));
    if (event === null) break;
    if (event.terminal === true) { terminal = event; break; }
  }
  assert(terminal !== null && terminal.kind === 'run-finished', `missing terminal event: ${JSON.stringify(terminal)}`);
  assert(JSON.stringify(terminal).toLowerCase().includes('cancel'), `not canceled: ${JSON.stringify(terminal)}`);
  console.log('P2 Web run: streaming and cancellation passed');

  const slowRun2 = await runStart('MOCK_SLOW', { retryBusy: true });
  const stream2 = await web.openStream('GET', `/sessions/${session}/runs/${slowRun2}/events`);
  assert(await stream2.status(15000) === 200, 'transport cancel stream status failed');
  let seen2 = '';
  const cancelDeadline2 = Date.now() + 30000;
  while (Date.now() < cancelDeadline2) {
    const event = await stream2.readSseEvent(Math.max(1, cancelDeadline2 - Date.now()));
    if (event === null) break;
    seen2 += JSON.stringify(event);
    if (seen2.includes('mock slow start')) break;
  }
  assert(seen2.includes('mock slow start'), 'transport cancel stream did not start');
  await stream2.cancel();
  let transportClosed = false;
  while (Date.now() < cancelDeadline2) {
    const event = await stream2.readSseEvent(Math.max(1, cancelDeadline2 - Date.now()));
    if (event === null) { transportClosed = true; break; }
  }
  assert(transportClosed, 'transport cancel did not close stream');
  const transportState = web.streams.get(stream2.stream);
  assert(transportState && transportState.closed && transportState.closeStatus === 1, `transport cancel status ${transportState?.closeStatus}`);
  const transportCleanup = await web.request(
    'POST',
    `/sessions/${session}/runs/${slowRun2}/cancel`,
    '{}',
    { 'Content-Type': 'application/json' },
    20000,
  );
  assert(
    transportCleanup.status === 200 || transportCleanup.status === 409,
    `transport cancel cleanup status ${transportCleanup.status}`,
  );
  console.log('P2 Web channel: transport WEB_CANCEL closed the stream');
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

  // P2 channels: TUI on hvc1, Shell on hvc2, Web proxy on hvc3.
  const shell = new PtyChannel(rawSend(2));
  const tui = new PtyChannel(rawSend(1));
  const web = new WebChannel(rawSend(3));
  portClients.set(1, tui);
  portClients.set(2, shell);
  portClients.set(3, web);
  await startPortPump();

  const shellReady = await shell.attach(10000);
  assert(shellReady.rows === 24 && shellReady.cols === 80, `shell ready ${JSON.stringify(shellReady)}`);
  await shell.line('echo PTY_SHELL_"OK"');
  await shell.waitFor('PTY_SHELL_OK', 10000);
  await shell.line('uname -m; id -un; pwd; echo PTY_INFO_"DONE"');
  await shell.waitFor('PTY_INFO_DONE', 10000);
  const shellInfo = decodeText(shell.buffer);
  assert(shellInfo.includes('i686') && shellInfo.includes('nxa') && shellInfo.includes('/workspace'), `shell info failed: ${shellInfo.slice(-400)}`);
  await shell.line(
    "bwrap --die-with-parent --new-session --unshare-all --proc /proc --dev /dev --ro-bind / / "
    + "/bin/sh -c 'echo NXA_BWRAP_OK' 2>&1; echo NXA_BWRAP_\"EXIT\"=$?",
  );
  await shell.waitFor('NXA_BWRAP_EXIT=0', 10000);
  assert(decodeText(shell.buffer).includes('NXA_BWRAP_OK'), 'bwrap as nxa failed');
  await shell.line('echo SLEEP_"READY"; sleep 30');
  await shell.waitFor('SLEEP_READY', 10000);
  await sleep(300);
  await shell.send('\x03');
  await sleep(300);
  await shell.line('echo PTY_CTRL_"C"');
  await shell.waitFor('PTY_CTRL_C', 10000);
  await shell.line('printf "héllo 世界\\n"; echo PTY_UTF8_"DONE"');
  await shell.waitFor('PTY_UTF8_DONE', 6000);
  assert(decodeText(shell.buffer).includes('héllo 世界'), 'PTY UTF-8 failed');
  await shell.line('stty -icanon -echo; echo PTY_STTY_"RAW"');
  await shell.waitFor('PTY_STTY_RAW', 6000);
  await shell.line('head -c 6000 > /tmp/paste.bin; echo PTY_PASTE_"DONE"');
  await sleep(150);
  await shell.send('A'.repeat(6000));
  await shell.waitFor('PTY_PASTE_DONE', 15000);
  await shell.line('stty icanon echo; echo PTY_STTY_"BACK"');
  await shell.waitFor('PTY_STTY_BACK', 6000);
  await shell.line('sha256sum /tmp/paste.bin; echo PTY_PASTE_"SUM"');
  await shell.waitFor('PTY_PASTE_SUM', 6000);
  const pasteDigest = crypto.createHash('sha256').update('A'.repeat(6000)).digest('hex');
  assert(decodeText(shell.buffer).includes(pasteDigest), 'PTY pasted bytes mismatch');
  console.log('P2 PTY Shell: Ctrl-C, UTF-8 and 6000-byte multi-frame paste passed');

  await shell.line('vi /workspace/pty.txt');
  await shell.waitFor('pty.txt', 10000);
  await sleep(600);
  for (const keys of ['i', 'pty-works', '\x1b']) {
    await shell.send(keys);
    await sleep(350);
  }
  await sleep(250);
  shell.clearOutputHistory();
  await shell.send(':wq\r');
  await shell.waitFor('/workspace $ ', 10000);
  await sleep(200);
  await shell.readAvailable(250);
  shell.clearOutputHistory();
  await shell.line('cat /workspace/pty.txt; echo PTY_VI_"DONE"');
  await shell.waitFor('PTY_VI_DONE', 10000);
  assert(decodeText(shell.buffer).includes('pty-works'), `vi save failed: ${decodeText(shell.buffer).slice(-400)}`);

  await shell.line('(sleep 1; echo PTY_MID_"OUTPUT"; sleep 2; echo PTY_PERSIST_"OK") &');
  await shell.detach();
  await sleep(3500);
  const persistedReady = await shell.attach(10000);
  assert(persistedReady.rows === 24 && persistedReady.cols === 80, 'shell reattach size changed');
  await shell.waitFor('PTY_PERSIST_OK', 10000);
  const persistedText = decodeText(shell.buffer);
  assert(persistedText.includes('PTY_MID_OUTPUT') && persistedText.includes('PTY_PERSIST_OK'), 'detached PTY output missing');
  console.log('P2 PTY Shell: attach, vi, detach/re-attach persistence passed');

  const tuiReady = await tui.attach(10000);
  assert(tuiReady.rows === 24 && tuiReady.cols === 80, `tui ready ${JSON.stringify(tuiReady)}`);
  await tui.waitFor('\x1b[', 15000);
  await tui.waitFor('nxa', 15000);
  await tui.resize(30, 100);
  const tuiResized = await tui.readAvailable(1000);
  await tui.detach();
  const tuiAgain = await tui.attach(10000);
  assert(tuiAgain.rows === 30 && tuiAgain.cols === 100, `tui reattach ${JSON.stringify(tuiAgain)}`);
  const tuiAfterAttach = await tui.readAvailable(500);
  assert(tuiResized.length + tuiAfterAttach.length > 0, 'tui produced no output after resize/reattach');
  console.log('P2 PTY TUI: render, resize, detach/re-attach passed');

  const health = await web.request('GET', '/health', undefined, undefined, 20000);
  assert(health.status === 200 && decodeText(health.body).replace(/\s/g, '').includes('"status":"ok"'), `health failed: ${health.status}`);
  const config = await web.request('GET', '/config', undefined, undefined, 20000);
  assert(config.status === 200 && typeof JSON.parse(decodeText(config.body)) === 'object', `config failed: ${config.status}`);
  const pageStream = await web.openStream('GET', '/');
  assert(await pageStream.status(15000) === 200, 'embedded page status failed');
  assert(pageStream.headers['x-frame-options']?.toUpperCase() === 'DENY', 'x-frame-options missing');
  assert(pageStream.headers['content-security-policy']?.includes("frame-ancestors 'none'"), 'frame-ancestors missing');
  assert((await pageStream.readAll(20000)).length > 1000, 'embedded page body too small');
  const denied = await web.request('GET', '/config', undefined, { Origin: 'http://evil.example' }, 20000);
  assert(denied.status === 403, `origin check failed: ${denied.status}`);
  const spoofed = await web.request(
    'GET', '/config', undefined,
    { Authorization: 'Bearer ' + '00'.repeat(32), Host: 'evil.test' },
    20000,
  );
  assert(spoofed.status === 200, `header rewrite failed: ${spoofed.status}`);
  console.log('P2 Web channel: authenticated API, native headers, origin check and header rewrite passed');

  if (withMock) await exerciseMockProvider(shell, web);

  await shell.line('exit');
  const exitCode = await shell.waitExit(10000);
  assert(exitCode === 0, `shell exit code ${exitCode}`);
  const restarted = await shell.restart(10000);
  assert(restarted.rows === 24 && restarted.cols === 80, 'shell restart size mismatch');
  await shell.line('echo PTY_RESTAR"TED"');
  await shell.waitFor('PTY_RESTARTED', 10000);
  await shell.resize(32, 110);
  await shell.line('stty size; echo PTY_SIZE_"DONE"');
  await shell.waitFor('PTY_SIZE_DONE', 10000);
  assert(decodeText(shell.buffer).includes('32 110'), 'shell resize not observed by stty');
  await shell.detach();
  const resizedShell = await shell.attach(10000);
  assert(resizedShell.rows === 32 && resizedShell.cols === 110, 'shell resized dims not reported');
  await shell.detach();
  console.log('P2 PTY Shell: exit, restart and resize passed');
  assert(pumpError === null, `port pump failed: ${pumpError}`);

  const cli = await command('uname -m; nxa -V; nxa --help | head -1; echo P0_CLI_DONE', 'P0_CLI_DONE');
  if (!cli.includes('i686') || !cli.includes('nxa 0.5.2-beta.0') || !cli.includes('Usage: nxa')) {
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
  const healthText = await command(
    `wget -qO- http://127.0.0.1:${port}/health; echo; echo P0_HEALTH_DONE`, 'P0_HEALTH_DONE',
  );
  if (!healthText.replace(/\s/g, '').includes('"status":"ok"')) throw new Error('health failed: ' + healthText.slice(-1000));
  const webText = await command(
    `wget -qO /tmp/web.html http://127.0.0.1:${port}/ && wc -c /tmp/web.html; echo P0_WEB_DONE`, 'P0_WEB_DONE',
  );
  const pageBytes = webText.match(/(\d+)\s+\/tmp\/web\.html/);
  if (!pageBytes || Number(pageBytes[1]) < 1000) throw new Error('web assertion failed: ' + webText.slice(-1000));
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
    `bwrap --die-with-parent --new-session --unshare-all --share-net --proc /proc --dev /dev --ro-bind / / `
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
    p2: { ptyShell: true, ptyTui: true, webChannel: true, resize: true, restart: true, mockRuns: withMock },
  }, null, 2));
  console.log(`P2 v86 browser smoke passed in ${((Date.now() - started) / 1000).toFixed(1)}s`);
  passed = true;
} catch (error) {
  const text = await serial().catch(() => '');
  await fs.writeFile(path.join(outDir, 'serial.log'), text);
  await fs.writeFile(path.join(outDir, 'failure.txt'), `${error.stack}\n\n${text.slice(-5000)}\n`);
  console.error('FAIL:', error.message);
  if (errors.length) console.error('browser errors:', errors);
} finally {
  pumpRunning = false;
  if (pumpPromise) await pumpPromise.catch(() => {});
  await browser.close();
  await new Promise((resolve) => server.close(resolve));
}
process.exit(passed ? 0 : 1);
