#!/usr/bin/env node
// Local P1 visual preview: serves a minimal v86 page with a visible serial
// terminal and automatic private installer over virtio-console.
import http from 'node:http';
import fs from 'node:fs/promises';
import path from 'node:path';

function option(name, fallback) {
  const index = process.argv.indexOf(`--${name}`);
  if (index >= 0 && process.argv[index + 1]) return process.argv[index + 1];
  if (fallback !== undefined) return fallback;
  throw new Error(`missing --${name}`);
}

const root = path.resolve(import.meta.dirname, '../..');
const artifacts = path.resolve(option('artifacts', path.join(root, 'dist/webvm')));
const v86Dir = path.resolve(option('v86-dir'));
const firmwareDir = path.resolve(option('firmware-dir'));
const protocolFile = path.join(root, 'scripts/webvm/installer-protocol.mjs');
const port = Number(option('port', '8787'));

const files = new Map([
  ['/v86/libv86.mjs', { file: path.join(v86Dir, 'build/libv86.mjs'), type: 'text/javascript' }],
  ['/v86/v86.wasm', { file: path.join(v86Dir, 'build/v86.wasm'), type: 'application/wasm' }],
  ['/firmware/seabios.bin', { file: path.join(firmwareDir, 'seabios.bin'), type: 'application/octet-stream' }],
  ['/firmware/vgabios.bin', { file: path.join(firmwareDir, 'vgabios.bin'), type: 'application/octet-stream' }],
  ['/nxa-webvm-bzImage', { file: path.join(artifacts, 'nxa-webvm-bzImage'), type: 'application/octet-stream' }],
  ['/nxa-webvm-rootfs.cpio.gz', { file: path.join(artifacts, 'nxa-webvm-rootfs.cpio.gz'), type: 'application/octet-stream' }],
  ['/nxa-i686-linux-musl', { file: path.join(artifacts, 'nxa-i686-linux-musl'), type: 'application/octet-stream' }],
  ['/installer-protocol.mjs', { file: protocolFile, type: 'text/javascript' }],
]);

const html = `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>nxa WebVM · P1 preview</title>
<style>
  :root { color-scheme: dark; }
  * { box-sizing: border-box; }
  body { margin: 0; background: #0b0f0d; color: #d7f5e2; font: 14px/1.4 ui-monospace,SFMono-Regular,Menlo,monospace; }
  header { padding: 12px 16px; border-bottom: 1px solid #1e3a2a; display: flex; gap: 12px; align-items: center; }
  header b { color: #7fffb0; letter-spacing: .04em; }
  #status { color: #9ab8a6; }
  main { padding: 12px; }
  #term { width: 100%; height: calc(100vh - 92px); resize: none; border: 1px solid #1e3a2a; border-radius: 6px;
          background: #050806; color: #d7f5e2; padding: 10px; font: inherit; outline: none; white-space: pre; overflow: auto; }
  #term:focus { border-color: #3f9b66; }
</style></head><body>
<header><b>nxa WebVM</b><span>P1 preview</span><span id="status">loading v86…</span></header>
<main><textarea id="term" spellcheck="false" autocomplete="off" aria-label="Linux serial terminal"></textarea></main>
<script type="module">
import { V86 } from '/v86/libv86.mjs';
import { Decoder, installOverChannel } from '/installer-protocol.mjs';

const term = document.getElementById('term');
const status = document.getElementById('status');
const controlBytes = [];
let vm;
let controlError = null;
const decoder = new Decoder();
const queued = [];

try {
  vm = new V86({
    wasm_path: '/v86/v86.wasm',
    bios: { url: '/firmware/seabios.bin' },
    vga_bios: { url: '/firmware/vgabios.bin' },
    bzimage: { url: '/nxa-webvm-bzImage' },
    initrd: { url: '/nxa-webvm-rootfs.cpio.gz' },
    cmdline: 'console=ttyS0,115200 rdinit=/init panic=-1',
    memory_size: 128 * 1024 * 1024,
    vga_memory_size: 2 * 1024 * 1024,
    autostart: true,
    serial_console: { type: 'textarea', container: term },
    virtio_console: { type: 'none' },
  });
  vm.add_listener('virtio-console0-output-bytes', (bytes) => {
    const data = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
    for (const byte of data) controlBytes.push(byte);
  });
  window.__previewVm = vm;
} catch (error) {
  status.textContent = 'v86 init failed: ' + error;
  throw error;
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
async function sendControl(bytes) {
  vm.bus.send('virtio-console0-input-bytes', Uint8Array.from(bytes));
  await sleep(8);
}
async function readControlFrame(waitMs) {
  const deadline = Date.now() + waitMs;
  for (;;) {
    if (queued.length) return queued.shift();
    if (controlError) throw controlError;
    if (controlBytes.length) {
      try {
        queued.push(...decoder.feed(Uint8Array.from(controlBytes)));
      } catch (error) {
        controlError = error;
        throw error;
      }
      controlBytes.length = 0;
      if (queued.length) return queued.shift();
    }
    if (Date.now() >= deadline) throw new Error('timed out waiting for guest installer');
    await sleep(10);
  }
}

status.textContent = 'booting Linux and waiting for installer…';
try {
  const packageResponse = await fetch('/nxa-i686-linux-musl');
  if (!packageResponse.ok) throw new Error('package download failed');
  const packageBytes = new Uint8Array(await packageResponse.arrayBuffer());
  const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', packageBytes));
  status.textContent = 'installing nxa over virtio-console…';
  const result = await installOverChannel({
    send: sendControl,
    readFrame: readControlFrame,
    packageBytes,
    buildId: 'nxa-webvm-guest-1-i686-linux6.18.7',
    digest,
    timeoutMs: 120000,
  });
  status.textContent = 'nxa installed (' + result.bytes + ' bytes) — focus terminal and type: nxa -V';
} catch (error) {
  status.textContent = 'install failed: ' + error.message;
  console.error(error);
}
</script></body></html>`;

const server = http.createServer(async (request, response) => {
  try {
    const pathname = new URL(request.url, 'http://localhost').pathname;
    if (pathname === '/') {
      response.writeHead(200, { 'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-store' });
      response.end(html);
      return;
    }
    if (pathname === '/favicon.ico') { response.writeHead(204); response.end(); return; }
    const route = files.get(pathname);
    if (!route) { response.writeHead(404); response.end('not found'); return; }
    const bytes = await fs.readFile(route.file);
    response.writeHead(200, { 'content-type': route.type, 'content-length': bytes.length, 'cache-control': 'no-store' });
    response.end(bytes);
  } catch (error) {
    response.writeHead(500);
    response.end(String(error));
  }
});
server.listen(port, '127.0.0.1', () => {
  console.log(`nxa WebVM preview: http://127.0.0.1:${port}`);
});
