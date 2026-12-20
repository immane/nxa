#!/usr/bin/env node
// P4 checkpoint-generation smoke test. Boots v86 in the VM Worker, exercises
// real guest PTY/workspace state, browser-local OPFS/IndexedDB generations,
// reload/restore, interrupted-save cleanup, two-tab locking, quota/corruption
// handling, incompatible-upgrade workspace recovery and reset.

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
if (!Number.isFinite(timeout) || timeout <= 0) throw new Error('--timeout must be milliseconds');

await fs.mkdir(outDir, { recursive: true });
const require = createRequire(import.meta.url);
const playwrightEntry = require.resolve('playwright-core', { paths: [playwrightDir] });
const playwright = await import(pathToFileURL(playwrightEntry).href);
const chromium = playwright.chromium ?? playwright.default?.chromium;
if (!chromium) throw new Error('playwright-core did not export chromium');

const sha256 = (bytes) => crypto.createHash('sha256').update(bytes).digest('hex');
const kernelBytes = await fs.readFile(kernel);
const initrdBytes = await fs.readFile(initrd);
const packageBytes = await fs.readFile(packagePath);

const baseConfig = {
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
  kernelSha256: sha256(kernelBytes),
  initrdSha256: sha256(initrdBytes),
  package: {
    url: '/package/nxa-i686-linux-musl',
    bytes: packageBytes.length,
    sha256: sha256(packageBytes),
  },
  cmdline: 'console=ttyS0,115200 rdinit=/init panic=-1',
  memoryBytes: 128 * 1024 * 1024,
  allowedPorts: [],
  providerBridge: { mode: 'offline', allowedOrigins: [] },
  checkpoint: {
    enabled: true,
    namespace: 'p4-main',
    autoSaveMs: 0,
    maxGenerations: 2,
    recoverWorkspaceOnMismatch: false,
  },
  installTimeoutMs: 90000,
  bootTimeoutMs: 60000,
};

const vmModules = new Set([
  'worker.js', 'client.js', 'sandbox.js', 'guest-channels.js', 'installer-protocol.js',
  'guest-port-limits.js', 'provider-bridge-host.js', 'provider-bridge-protocol.js',
]);
const bridgeModules = new Set(['direct.js', 'offline.js', 'protocol.js', 'index.js', 'relay.js']);
const storageModules = new Set(['checkpoint-store.js']);

const files = new Map([
  ['/v86/libv86.mjs', { file: path.join(v86Dir, 'build/libv86.mjs'), type: 'text/javascript' }],
  ['/v86/v86.wasm', { file: path.join(v86Dir, 'build/v86.wasm'), type: 'application/wasm' }],
  ['/firmware/seabios.bin', { file: path.join(firmwareDir, 'seabios.bin'), type: 'application/octet-stream' }],
  ['/firmware/vgabios.bin', { file: path.join(firmwareDir, 'vgabios.bin'), type: 'application/octet-stream' }],
  ['/image/bzImage', { file: kernel, type: 'application/octet-stream' }],
  ['/image/rootfs.cpio.gz', { file: initrd, type: 'application/octet-stream' }],
  ['/package/nxa-i686-linux-musl', { file: packagePath, type: 'application/octet-stream' }],
]);

const harnessHtml = `<!doctype html>
<meta charset="utf-8"><title>P4 checkpoint harness</title>
<script type="module">
import { createGuestVmClient } from '/lib/vm/client.js';
const p4 = window.__p4 = {
  client: null,
  ptys: {},
  statuses: [],
  checkpointEvents: [],
  async connect(overrides = {}) {
    if (p4.client) {
      try { p4.client.close(); } catch {}
      p4.client = null;
    }
    p4.ptys = {};
    const base = await (await fetch('/webvm/config.json', { cache: 'no-store' })).json();
    const checkpoint = { ...base.checkpoint, ...(overrides.checkpoint || {}) };
    const config = { ...base, ...overrides, checkpoint };
    p4.statuses = [];
    p4.checkpointEvents = [];
    const client = await createGuestVmClient({
      config,
      onStatus: (entry) => p4.statuses.push(entry),
      onCheckpoint: (entry) => p4.checkpointEvents.push(entry),
    });
    p4.client = client;
    await client.waitReady(120000);
    return {
      generation: client.config.generation,
      checkpoint: await client.checkpointStatus(),
      statuses: p4.statuses,
    };
  },
  async status() { return p4.client.checkpointStatus(); },
  async events() { return p4.checkpointEvents.slice(); },
  async request(req) {
    const result = await p4.client.request(req);
    return {
      status: result.status,
      headers: result.headers,
      bodyLength: result.body.length,
      bodyText: new TextDecoder().decode(result.body),
    };
  },
  async ptyAttach(channel = 2, timeoutMs = 15000) {
    const pty = await p4.client.attachPty(channel, timeoutMs);
    p4.ptys[channel] = pty;
    return { rows: pty.rows, cols: pty.cols };
  },
  async ptySend(data, channel = 2) { await p4.ptys[channel].send(data); return true; },
  async ptyWait(text, timeoutMs = 10000, channel = 2) {
    return p4.ptys[channel].waitFor(text, timeoutMs);
  },
  ptyText(channel = 2) { return p4.ptys[channel]?.text ?? ''; },
  async ptyResize(rows, cols, channel = 2) { return p4.ptys[channel].resize(rows, cols); },
  async save(options = {}) { return p4.client.saveCheckpoint(options); },
  async exportWorkspace() {
    const data = await p4.client.exportWorkspace();
    return Array.from(data);
  },
  async recoverWorkspace() { return p4.client.recoverWorkspace(); },
  async reset() { return p4.client.reset(); },
};
window.__p4Ready = p4;
</script>`;

let server = null;
const serverRequests = [];

async function startServer() {
  server = http.createServer(async (request, response) => {
    try {
      const pathname = new URL(request.url, 'http://localhost').pathname;
      if (pathname === '/') {
        response.writeHead(200, { 'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-store' });
        response.end(harnessHtml);
        return;
      }
      if (pathname === '/webvm/config.json') {
        const body = Buffer.from(JSON.stringify(baseConfig));
        response.writeHead(200, { 'content-type': 'application/json', 'content-length': body.length, 'cache-control': 'no-store' });
        response.end(body);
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
      if (pathname === '/favicon.ico') { response.writeHead(204); response.end(); return; }
      const route = files.get(pathname);
      if (!route) { response.writeHead(404); response.end('not found'); return; }
      const bytes = await fs.readFile(route.file);
      serverRequests.push(pathname);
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
  return `http://127.0.0.1:${server.address().port}`;
}

const base = await startServer();
const browser = await chromium.launch({ headless: true, executablePath: chromiumPath });
const context = await browser.newContext();
const page = await context.newPage();
page.setDefaultTimeout(timeout);
const pageErrors = [];
const watchPage = (target) => {
  target.on('pageerror', (error) => pageErrors.push(error.stack || String(error)));
  target.on('console', (message) => {
    if (message.type() === 'error') pageErrors.push(message.text());
  });
};
watchPage(page);

async function connect(target, overrides = {}) {
  await target.goto(`${base}/`, { waitUntil: 'domcontentloaded' });
  await target.waitForFunction(() => Boolean(window.__p4Ready));
  return target.evaluate(async (options) => window.__p4.connect(options), overrides);
}

async function connectExisting(target, overrides = {}) {
  await target.reload({ waitUntil: 'domcontentloaded' });
  await target.waitForFunction(() => Boolean(window.__p4Ready));
  return target.evaluate(async (options) => window.__p4.connect(options), overrides);
}

async function p4(target, method, ...args) {
  return target.evaluate(async ({ name, values }) => {
    try {
      return { ok: true, value: await window.__p4[name](...values) };
    } catch (error) {
      return { ok: false, error: error?.message || String(error), code: error?.code || null };
    }
  }, { name: method, values: args });
}

const result = {
  mode: 'checkpoint',
  flags: {},
  config: {
    guestBuildId: buildId,
    kernelSha256: baseConfig.kernelSha256,
    initrdSha256: baseConfig.initrdSha256,
    packageSha256: baseConfig.package.sha256,
  },
};
const started = Date.now();
let passed = false;
try {
  // 1. Fresh boot with empty browser storage.
  const firstBootStarted = Date.now();
  const first = await connect(page);
  result.freshBootMs = Date.now() - firstBootStarted;
  assert(first.checkpoint.enabled && first.checkpoint.writable, `checkpoint store not writable: ${JSON.stringify(first.checkpoint)}`);
  assert(first.checkpoint.state === 'fresh', `initial checkpoint state ${first.checkpoint.state}`);
  assert(first.checkpoint.generations.length === 1, `clean initial checkpoint was not saved: ${JSON.stringify(first.checkpoint)}`);
  const initialGeneration = first.checkpoint.pointer.current;
  assert(initialGeneration && first.checkpoint.generations[0].id === initialGeneration, 'initial checkpoint pointer missing');
  const firstEvents = await p4(page, 'events');
  assert(firstEvents.ok && firstEvents.value.some((event) => event.state === 'saved' && event.initial === true && event.automatic === true),
    'initial checkpoint saved event missing');
  const readyStatus = first.statuses.find((entry) => entry.state === 'ready');
  assert(readyStatus?.initialCheckpoint === true, 'ready status did not report the initial checkpoint');
  result.initialCheckpoint = {
    generationId: initialGeneration,
    stateBytes: first.checkpoint.generations[0].stateBytes,
    workspaceBytes: first.checkpoint.generations[0].workspaceBytes,
  };
  result.flags.freshBoot = true;
  result.flags.initialCheckpoint = true;
  console.log(`P4: fresh boot installed guest and saved clean initial checkpoint in ${(result.freshBootMs / 1000).toFixed(1)}s`);

  // 1b. Return visit restores that initial ready state directly without install.
  const initialReloadStarted = Date.now();
  const initialReload = await connectExisting(page);
  result.initialRestoreMs = Date.now() - initialReloadStarted;
  assert(initialReload.checkpoint.state === 'restored', `initial reload state ${initialReload.checkpoint.state}`);
  assert(initialReload.checkpoint.pointer.current === initialGeneration, 'initial reload restored a different generation');
  assert(initialReload.statuses.some((entry) => entry.state === 'restoring'), 'initial reload did not restore');
  result.flags.initialRestore = true;
  console.log(`P4: return visit skipped boot/install and restored the initial state in ${(result.initialRestoreMs / 1000).toFixed(1)}s`);

  // 2. Create workspace state and unsaved vi buffer through the real PTY.
  const attach = await p4(page, 'ptyAttach', 2);
  assert(attach.ok, `shell attach failed: ${JSON.stringify(attach)}`);
  await p4(page, 'ptyWait', '$ ', 15000);
  const shellEval = async (command, marker, waitMs = 15000) => {
    const before = await page.evaluate(() => window.__p4.ptyText(2).length);
    const split = Math.max(1, Math.floor(marker.length / 2));
    await p4(page, 'ptySend', `${command} && echo ${marker.slice(0, split)}"${marker.slice(split)}"\r`);
    const reply = await p4(page, 'ptyWait', marker, waitMs);
    assert(reply.ok, `shell command failed (${marker}): ${JSON.stringify(reply)}`);
    return String(reply.value).slice(before);
  };
  await shellEval("printf 'saved-v1\\n' > /workspace/checkpoint.txt", 'P4_SAVED');
  await shellEval('vi /workspace/unsaved.txt', 'unsaved.txt');
  await sleep(800);
  await p4(page, 'ptySend', 'i');
  await sleep(200);
  await p4(page, 'ptySend', 'unsaved-buffer-text');
  await sleep(300);
  await p4(page, 'ptySend', '\x1b');
  await sleep(300);
  const beforeSaveText = await page.evaluate(() => window.__p4.ptyText(2));
  assert(beforeSaveText.includes('unsaved-buffer-text'), 'unsaved vi buffer did not render in shell PTY');
  result.flags.unsavedVi = true;

  // 3. Manual checkpoint save; pause the VM only for the machine capture.
  const saveStarted = Date.now();
  const saved = await p4(page, 'save');
  assert(saved.ok && saved.value.ok, `manual save failed: ${JSON.stringify(saved)}`);
  assert(saved.value.stateBytes > 1024 * 1024, `checkpoint state too small: ${saved.value.stateBytes}`);
  assert(saved.value.pausedMs >= 0 && saved.value.pausedMs < 10000, `pause bound exceeded: ${saved.value.pausedMs}`);
  const events = await p4(page, 'events');
  assert(events.ok && events.value.some((event) => event.state === 'saved'), 'saved event missing');
  result.firstSave = { ...saved.value, wallMs: Date.now() - saveStarted };
  result.flags.manualSave = true;
  console.log(`P4: saved generation ${saved.value.generationId} (${saved.value.stateBytes} B state, pause ${saved.value.pausedMs} ms)`);

  const workspace = await p4(page, 'exportWorkspace');
  assert(workspace.ok && workspace.value.length > 512, `workspace export too small: ${workspace.value?.length}`);
  const workspaceText = Buffer.from(workspace.value).toString('latin1');
  assert(workspaceText.includes('checkpoint.txt'), 'workspace export missing checkpoint.txt');
  assert(!workspaceText.includes('unsaved-buffer-text'), 'unsaved vi buffer unexpectedly exported as a file');
  result.workspaceExportBytes = workspace.value.length;
  result.flags.workspaceExport = true;

  // 4. Reload the page (worker gone, OPFS/IDB kept) and restore the checkpoint.
  const reloadStarted = Date.now();
  const restored = await connectExisting(page);
  result.reloadRestoreMs = Date.now() - reloadStarted;
  assert(restored.checkpoint.state === 'restored', `reload state ${restored.checkpoint.state}`);
  assert(restored.checkpoint.pointer.current === saved.value.generationId, 'restored pointer mismatch');
  assert(restored.statuses.some((entry) => entry.state === 'restoring'), 'restoring status missing');
  result.flags.reloadRestore = true;
  console.log(`P4: reload restored generation in ${(result.reloadRestoreMs / 1000).toFixed(1)}s`);

  const attachRestored = await p4(page, 'ptyAttach', 2);
  assert(attachRestored.ok, `restored shell attach failed: ${JSON.stringify(attachRestored)}`);
  await sleep(400);
  // vi is still alive on the restored machine with its unsaved buffer.
  await p4(page, 'ptySend', ':wq\r');
  const promptAgain = await p4(page, 'ptyWait', '/workspace $ ', 15000);
  assert(promptAgain.ok, `restored vi did not return to shell: ${JSON.stringify(promptAgain).slice(0, 400)}`);
  const shellAfterRestore = await shellEval('cat /workspace/unsaved.txt', 'P4_UNSAVED_RESTORED', 20000);
  assert(shellAfterRestore.includes('unsaved-buffer-text'), `restored vi buffer did not save: ${shellAfterRestore.slice(-500)}`);
  const checkpointFile = await shellEval('cat /workspace/checkpoint.txt', 'P4_FILE_RESTORED');
  assert(checkpointFile.includes('saved-v1'), `workspace file missing after restore: ${checkpointFile}`);
  result.flags.unsavedViRestored = true;
  console.log('P4: reload during unsaved vi editing preserved the live buffer and workspace');

  // 5. Save a second generation after the restored vi wrote its file.
  const savedSecond = await p4(page, 'save');
  assert(savedSecond.ok && savedSecond.value.ok, `second save failed: ${JSON.stringify(savedSecond)}`);
  assert(savedSecond.value.generationId !== saved.value.generationId, 'second save reused generation id');
  const statusTwo = await p4(page, 'status');
  assert(statusTwo.ok && statusTwo.value.generations.length === 2, 'second generation not retained with previous');
  const firstId = saved.value.generationId;
  const secondId = savedSecond.value.generationId;
  result.secondSave = savedSecond.value;

  // 6. Corrupt the current generation blob; restore must fall back to previous.
  const corruptResult = await page.evaluate(async ({ namespace, generationId }) => {
    const root = await navigator.storage.getDirectory();
    const top = await root.getDirectoryHandle('nxa-webvm-checkpoints');
    const dir = await top.getDirectoryHandle(namespace);
    const handle = await dir.getFileHandle(`${generationId}-state.bin`);
    const writable = await handle.createWritable();
    await writable.write(new Uint8Array([0, 1, 2, 3]));
    await writable.close();
    return true;
  }, { namespace: 'p4-main', generationId: secondId });
  assert(corruptResult, 'failed to corrupt state blob');
  const recoveredBoot = await connectExisting(page);
  assert(recoveredBoot.checkpoint.state === 'recovered', `corrupt fallback state ${recoveredBoot.checkpoint.state}`);
  assert(recoveredBoot.checkpoint.pointer.current === firstId, `corrupt fallback selected ${recoveredBoot.checkpoint.pointer.current}, expected ${firstId}`);
  assert(recoveredBoot.statuses.some((entry) => entry.state === 'ready'), 'recovered worker not ready');
  result.flags.corruptFallback = true;
  console.log('P4: corrupted current generation fell back to the previous valid generation');

  // 7. Storage-only deterministic checks for interrupted save, quota failure and namespace reset isolation.
  const storeChecks = await page.evaluate(async () => {
    const { CheckpointStore } = await import('/lib/storage/checkpoint-store.js');
    const identity = { test: true, variant: 1 };
    const stateA = new Uint8Array([1, 2, 3, 4]);
    const workspaceA = new Uint8Array([5, 6, 7]);
    const interruptedNs = 'p4-interrupted';
    const quotaNs = 'p4-quota';
    const otherNs = 'p4-other';
    const interrupted = await CheckpointStore.open({ namespace: interruptedNs });
    await interrupted.acquireWriterLock();
    const first = await interrupted.saveGeneration({ identity, stateBytes: stateA, workspaceBytes: workspaceA });
    const staged = await interrupted.stageGeneration({ identity, stateBytes: new Uint8Array([9, 9, 9]), workspaceBytes: new Uint8Array([8, 8]) });
    await interrupted.close();
    const reopened = await CheckpointStore.open({ namespace: interruptedNs });
    await reopened.acquireWriterLock();
    const removed = await reopened.cleanupOrphans();
    const loaded = await reopened.loadCurrent(identity);
    const interruptedOk = removed.includes(`${staged.id}-state.bin`)
      && loaded.status === 'ok'
      && loaded.generationId === first.id
      && loaded.stateBytes.byteLength === stateA.length;
    await reopened.close();

    const quota = await CheckpointStore.open({
      namespace: quotaNs,
      crudHooks: {
        beforeWrite({ name }) {
          if (name.includes('state.bin') && name > '') {
            const error = new DOMException('quota exceeded for test', 'QuotaExceededError');
            throw error;
          }
        },
      },
    });
    await quota.acquireWriterLock();
    let quotaCode = null;
    try {
      await quota.saveGeneration({ identity, stateBytes: stateA, workspaceBytes: workspaceA });
    } catch (error) {
      quotaCode = error.code;
    }
    const quotaMeta = await quota.describe();
    await quota.close();
    const quotaOk = quotaCode === 'quota' && quotaMeta.pointer.current === null;

    const isolationA = await CheckpointStore.open({ namespace: 'p4-reset-a' });
    const isolationB = await CheckpointStore.open({ namespace: otherNs });
    await isolationA.acquireWriterLock();
    await isolationB.acquireWriterLock();
    await isolationA.saveGeneration({ identity, stateBytes: stateA, workspaceBytes: workspaceA });
    await isolationB.saveGeneration({ identity, stateBytes: stateA, workspaceBytes: workspaceA });
    await isolationA.reset();
    const afterResetA = await isolationA.describe();
    const afterResetB = await isolationB.describe();
    await isolationA.close();
    await isolationB.close();
    const isolationOk = afterResetA.generations.length === 0 && afterResetB.generations.length === 1;
    return { interruptedOk, quotaOk, isolationOk, removed, quotaMeta, afterResetA, afterResetB };
  });
  assert(storeChecks.interruptedOk, `interrupted-save cleanup failed: ${JSON.stringify(storeChecks)}`);
  assert(storeChecks.quotaOk, `quota failure handling failed: ${JSON.stringify(storeChecks)}`);
  assert(storeChecks.isolationOk, `reset namespace isolation failed: ${JSON.stringify(storeChecks)}`);
  result.flags.interruptedSave = true;
  result.flags.quotaFailure = true;
  result.flags.resetIsolation = true;
  console.log('P4: interrupted-save cleanup, quota failure and reset namespace isolation passed');

  // 8. Two tabs in the same origin: second worker is locked and cannot save/reset.
  const page2 = await context.newPage();
  watchPage(page2);
  const secondTab = await connect(page2);
  assert(secondTab.checkpoint.writable === false && secondTab.checkpoint.state === 'locked',
    `second tab not locked: ${JSON.stringify(secondTab.checkpoint)}`);
  const secondSave = await p4(page2, 'save');
  assert(secondSave.ok && secondSave.value.ok === false && secondSave.value.code === 'locked',
    `second tab save was not rejected: ${JSON.stringify(secondSave)}`);
  const secondReset = await p4(page2, 'reset');
  assert(!secondReset.ok && (secondReset.code === 'locked' || /locked|another tab/i.test(secondReset.error)),
    `second tab reset was not rejected: ${JSON.stringify(secondReset)}`);
  const firstStatus = await p4(page, 'status');
  assert(firstStatus.ok && firstStatus.value.generations.length >= 2, 'first tab state changed while second tab opened');
  await page2.close();
  result.flags.twoTabs = true;
  console.log('P4: second tab detected writer lock and could not save or reset');

  // 9. Incompatible upgrade: clean boot and explicit workspace recovery.
  await page.evaluate(() => window.__p4.client.close());
  const upgradeBase = {
    checkpoint: { namespace: 'p4-upgrade', autoSaveMs: 0 },
  };
  await connect(page, upgradeBase);
  await p4(page, 'ptyAttach', 2);
  await p4(page, 'ptyWait', '$ ', 15000);
  await shellEval("printf 'recover-me\\n' > /workspace/upgrade.txt", 'P4_UPGRADE_PREP');
  const upgradeSaved = await p4(page, 'save');
  assert(upgradeSaved.ok && upgradeSaved.value.ok, `upgrade save failed: ${JSON.stringify(upgradeSaved)}`);
  const oldGeneration = upgradeSaved.value.generationId;
  await page.evaluate(() => window.__p4.client.close());

  const upgraded = await connectExisting(page, {
    kernelSha256: 'f'.repeat(64),
    checkpoint: { namespace: 'p4-upgrade', autoSaveMs: 0 },
  });
  assert(upgraded.checkpoint.state === 'incompatible', `upgrade state ${upgraded.checkpoint.state}`);
  assert(upgraded.checkpoint.pointer.current === oldGeneration, 'incompatible checkpoint was silently discarded');
  assert(upgraded.checkpoint.pendingWorkspaceRecovery === true, 'upgrade workspace recovery not offered');
  await p4(page, 'ptyAttach', 2);
  await p4(page, 'ptyWait', '$ ', 15000);
  const missingBefore = await shellEval('test ! -e /workspace/upgrade.txt', 'P4_CLEAN_BOOT', 5000);
  assert(missingBefore.includes('P4_CLEAN_BOOT'), 'incompatible clean boot unexpectedly contained old workspace');
  const recovery = await p4(page, 'recoverWorkspace');
  assert(recovery.ok && recovery.value.bytes > 0, `workspace recovery failed: ${JSON.stringify(recovery)}`);
  const recoveredFile = await shellEval('cat /workspace/upgrade.txt', 'P4_WORKSPACE_RECOVERED');
  assert(recoveredFile.includes('recover-me'), `recovered workspace content missing: ${recoveredFile}`);
  result.flags.upgradeWorkspaceRecovery = true;
  console.log('P4: incompatible upgrade booted clean and recovered the workspace archive');

  // 10. Reset stops the worker, clears only this demo namespace, and a new boot is clean.
  const resetResult = await p4(page, 'reset');
  assert(resetResult.ok && resetResult.value.ok, `reset failed: ${JSON.stringify(resetResult)}`);
  const afterReset = await page.evaluate(async () => {
    const { CheckpointStore } = await import('/lib/storage/checkpoint-store.js');
    const store = await CheckpointStore.open({ namespace: 'p4-upgrade' });
    await store.acquireWriterLock();
    const description = await store.describe();
    await store.close();
    return description;
  });
  assert(afterReset.generations.length === 0, `reset left generations: ${JSON.stringify(afterReset)}`);
  const cleanAgain = await connect(page, { checkpoint: { namespace: 'p4-upgrade', autoSaveMs: 0 } });
  assert(cleanAgain.checkpoint.state === 'fresh', `post-reset boot state ${cleanAgain.checkpoint.state}`);
  result.flags.reset = true;
  console.log('P4: reset cleared only the demo namespace and produced a clean boot');

  // 11. Non-persistent option and dirty-activity/visibility automatic saves.
  await page.evaluate(() => window.__p4.client?.close());
  const nonPersistent = await connect(page, { checkpoint: { enabled: false } });
  assert(nonPersistent.checkpoint.enabled === false && nonPersistent.checkpoint.writable === false,
    `non-persistent mode still enabled storage: ${JSON.stringify(nonPersistent.checkpoint)}`);
  const nonPersistentSave = await p4(page, 'save');
  assert(nonPersistentSave.ok && nonPersistentSave.value.ok === false
    && (nonPersistentSave.value.code === 'disabled' || nonPersistentSave.value.code === 'unavailable'),
    `non-persistent save was not rejected: ${JSON.stringify(nonPersistentSave)}`);
  result.flags.nonPersistent = true;

  await page.evaluate(() => window.__p4.client?.close());
  const auto = await connect(page, { checkpoint: { namespace: 'p4-autosave', autoSaveMs: 500 } });
  assert(auto.checkpoint.writable && auto.checkpoint.storage === 'opfs', 'autosave store not writable');
  const health = await p4(page, 'request', { method: 'GET', path: '/health' });
  assert(health.ok && health.value.status === 200, `health request failed: ${JSON.stringify(health)}`);
  let autoStatus = null;
  for (let attempt = 0; attempt < 40; attempt += 1) {
    const status = await p4(page, 'status');
    if (status.ok && status.value.generations.length >= 1) {
      autoStatus = status.value;
      break;
    }
    await sleep(150);
  }
  assert(autoStatus && autoStatus.generations.length >= 1, 'periodic autosave did not create a generation');
  const autoEvents = await p4(page, 'events');
  assert(autoEvents.ok && autoEvents.value.some((event) => event.state === 'saved' && event.automatic === true),
    'automatic save event missing');
  result.autosave = {
    generationId: autoStatus.generations[0].id,
    stateBytes: autoStatus.generations[0].stateBytes,
    automatic: true,
  };
  result.flags.periodicSave = true;

  await page.evaluate(() => {
    Object.defineProperty(document, 'visibilityState', { value: 'hidden', configurable: true });
    document.dispatchEvent(new Event('visibilitychange'));
  });
  let visibilityStatus = null;
  for (let attempt = 0; attempt < 40; attempt += 1) {
    const status = await p4(page, 'status');
    if (status.ok && status.value.generations.length >= 2) {
      visibilityStatus = status.value;
      break;
    }
    await sleep(150);
  }
  assert(visibilityStatus && visibilityStatus.generations.length >= 2,
    'visibilitychange did not request a checkpoint save');
  result.flags.visibilitySave = true;
  console.log('P4: non-persistent mode, dirty-activity periodic save and visibility save passed');

  if (pageErrors.length > 0) throw new Error(`browser errors: ${JSON.stringify(pageErrors.slice(0, 5))}`);
  result.totalMs = Date.now() - started;
  await fs.writeFile(path.join(outDir, 'result.json'), JSON.stringify(result, null, 2));
  console.log(`P4 checkpoint browser smoke passed in ${(result.totalMs / 1000).toFixed(1)}s`);
  passed = true;
} catch (error) {
  result.pageErrors = pageErrors.slice(0, 10);
  await fs.writeFile(path.join(outDir, 'failure.txt'), `${error.stack}\n${JSON.stringify(result, null, 2)}\n`);
  console.error('FAIL:', error.message);
  if (pageErrors.length) console.error('browser errors:', pageErrors.slice(0, 5));
} finally {
  await browser.close();
  await new Promise((resolve) => server.close(resolve));
}
process.exit(passed ? 0 : 1);
