// Web Worker VM host for the browser demo. Runs v86 off the main thread and
// exposes a MessagePort RPC for streaming guest-port HTTP/SSE requests. The
// worker validates the sender's generation, target port allowlist, method,
// headers, path and size before forwarding through the hvc3 guest channel.

import {
  ChannelTimeoutError,
  WebChannel,
  toBytes,
} from './guest-channels.js';
import { Decoder, installOverChannel } from './installer-protocol.js';
import { GUEST_PORT_PROXY } from './guest-port-limits.js';
import { createProviderBridgeHost } from './provider-bridge-host.js';

let port = null;
let config = null;
let vm = null;
let web = null;
let providerHost = null;
let ready = false;
let active = new Map();
let allowedPorts = new Set();

const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function post(message, transfer) {
  if (!port) return;
  try {
    if (transfer && transfer.length > 0) port.postMessage(message, transfer);
    else port.postMessage(message);
  } catch {
    // Main thread closed the channel; requests still clean up in finally.
  }
}

function postStatus(state, detail = {}) {
  post({ type: 'status', state, ...detail });
}

function failConnection(error) {
  const message = sanitizeError(error);
  postStatus('error', { message });
  for (const [id, entry] of active) {
    post({ type: 'response.error', id, message });
    entry.cancelled = true;
    if (entry.stream) entry.stream.cancel().catch(() => {});
  }
  active.clear();
}

function sanitizeError(error) {
  const raw = error instanceof Error ? error.message : String(error ?? 'request failed');
  const cleaned = raw.replace(/[\r\n\0]+/g, ' ').trim();
  return (cleaned || 'request failed').slice(0, 240);
}

function resolveUrl(value, field) {
  if (typeof value !== 'string' || value.length === 0 || value.length > 2048) {
    throw new Error(`invalid ${field}`);
  }
  let parsed;
  try {
    parsed = new URL(value, self.location.href);
  } catch {
    throw new Error(`invalid ${field}`);
  }
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
    throw new Error(`unsupported ${field} protocol`);
  }
  if (parsed.username || parsed.password) throw new Error(`credentials not allowed in ${field}`);
  return parsed.href;
}

function validateConfig(input) {
  if (!input || typeof input !== 'object' || Array.isArray(input)) throw new Error('invalid config');
  if (input.protocolVersion !== GUEST_PORT_PROXY.PROTOCOL_VERSION) throw new Error('unsupported VM protocol version');
  if (typeof input.generation !== 'string' || input.generation.length === 0 || input.generation.length > 128) {
    throw new Error('invalid channel generation');
  }
  if (typeof input.guestBuildId !== 'string' || input.guestBuildId.length === 0 || input.guestBuildId.length > 63) {
    throw new Error('invalid guest build id');
  }
  if (!input.v86 || typeof input.v86 !== 'object') throw new Error('missing v86 config');
  if (!input.package || typeof input.package !== 'object') throw new Error('missing package config');
  if (typeof input.package.sha256 !== 'string' || !/^[0-9a-f]{64}$/i.test(input.package.sha256)) {
    throw new Error('invalid package sha256');
  }
  if (!Number.isInteger(input.package.bytes) || input.package.bytes <= 0 || input.package.bytes > 16 * 1024 * 1024) {
    throw new Error('invalid package size');
  }
  const ports = input.allowedPorts ?? [];
  if (!Array.isArray(ports) || ports.length > GUEST_PORT_PROXY.MAX_PORTS) throw new Error('invalid allowed ports');
  const unique = new Set();
  for (const value of ports) {
    if (!Number.isInteger(value) || value < 1 || value > 65535 || unique.has(value)) {
      throw new Error('invalid allowed port');
    }
    unique.add(value);
  }
  const memoryBytes = input.memoryBytes ?? 128 * 1024 * 1024;
  if (!Number.isInteger(memoryBytes) || memoryBytes < 16 * 1024 * 1024 || memoryBytes > 512 * 1024 * 1024) {
    throw new Error('invalid memory size');
  }
  const providerBridgeInput = input.providerBridge ?? { mode: 'offline', allowedOrigins: [] };
  if (!providerBridgeInput || typeof providerBridgeInput !== 'object' || Array.isArray(providerBridgeInput)) {
    throw new Error('invalid provider bridge config');
  }
  const providerMode = providerBridgeInput.mode ?? 'offline';
  if (providerMode !== 'direct' && providerMode !== 'offline') {
    throw new Error('invalid provider bridge mode');
  }
  const providerOriginsInput = providerBridgeInput.allowedOrigins ?? [];
  if (!Array.isArray(providerOriginsInput) || providerOriginsInput.length > 32) {
    throw new Error('invalid provider allowed origins');
  }
  const providerOrigins = [];
  for (const value of providerOriginsInput) {
    let origin;
    try {
      origin = new URL(value);
    } catch {
      throw new Error('invalid provider origin');
    }
    if (origin.protocol !== 'https:' || origin.username || origin.password
        || origin.pathname !== '/' || origin.search || origin.hash) {
      throw new Error('invalid provider origin');
    }
    if (!providerOrigins.includes(origin.origin)) providerOrigins.push(origin.origin);
  }
  if (providerMode === 'direct' && providerOrigins.length === 0) {
    throw new Error('direct provider bridge requires allowed origins');
  }
  return {
    protocolVersion: input.protocolVersion,
    generation: input.generation,
    guestBuildId: input.guestBuildId,
    v86: {
      moduleUrl: resolveUrl(input.v86.moduleUrl, 'v86.moduleUrl'),
      wasmUrl: resolveUrl(input.v86.wasmUrl, 'v86.wasmUrl'),
      biosUrl: resolveUrl(input.v86.biosUrl, 'v86.biosUrl'),
      vgaBiosUrl: resolveUrl(input.v86.vgaBiosUrl, 'v86.vgaBiosUrl'),
    },
    kernelUrl: resolveUrl(input.kernelUrl, 'kernelUrl'),
    initrdUrl: resolveUrl(input.initrdUrl, 'initrdUrl'),
    package: {
      url: resolveUrl(input.package.url, 'package.url'),
      bytes: input.package.bytes,
      sha256: input.package.sha256.toLowerCase(),
    },
    cmdline: typeof input.cmdline === 'string' && input.cmdline.length > 0
      ? input.cmdline
      : 'console=ttyS0,115200 rdinit=/init panic=-1',
    memoryBytes,
    vgaMemoryBytes: 2 * 1024 * 1024,
    allowedPorts: [...unique].sort((a, b) => a - b),
    providerBridge: {
      mode: providerMode,
      allowedOrigins: providerOrigins,
    },
    installTimeoutMs: Number.isFinite(input.installTimeoutMs) ? input.installTimeoutMs : 90000,
    bootTimeoutMs: Number.isFinite(input.bootTimeoutMs) ? input.bootTimeoutMs : 60000,
  };
}

function hexOf(bytes) {
  let output = '';
  for (const byte of bytes) output += byte.toString(16).padStart(2, '0');
  return output;
}

function makeInstallerChannel() {
  const decoder = new Decoder();
  const queue = [];
  const waiters = [];
  let failure = null;
  const fail = (error) => {
    failure = error instanceof Error ? error : new Error(String(error));
    while (waiters.length > 0) {
      const waiter = waiters.shift();
      clearTimeout(waiter.timer);
      waiter.reject(failure);
    }
  };
  const push = (frame) => {
    const waiter = waiters.shift();
    if (waiter) {
      clearTimeout(waiter.timer);
      waiter.resolve(frame);
    } else {
      queue.push(frame);
    }
  };
  const feed = (bytes) => {
    try {
      for (const frame of decoder.feed(bytes)) push(frame);
    } catch (error) {
      fail(error);
    }
  };
  const readFrame = (timeoutMs) => {
    if (queue.length > 0) return Promise.resolve(queue.shift());
    if (failure) return Promise.reject(failure);
    return new Promise((resolve, reject) => {
      const waiter = { resolve, reject, timer: null };
      waiter.timer = setTimeout(() => {
        const index = waiters.indexOf(waiter);
        if (index >= 0) waiters.splice(index, 1);
        reject(new Error('timed out waiting for installer frame'));
      }, timeoutMs);
      waiters.push(waiter);
    });
  };
  return { feed, readFrame };
}

function makeSerialMarker() {
  let text = '';
  let settled = false;
  let resolvePromise = null;
  let rejectPromise = null;
  const promise = new Promise((resolve, reject) => {
    resolvePromise = resolve;
    rejectPromise = reject;
  });
  const finish = (error) => {
    if (settled) return;
    settled = true;
    if (error) rejectPromise(error);
    else resolvePromise();
  };
  const feed = (byte) => {
    text += String.fromCharCode(byte);
    if (text.length > 65536) text = text.slice(-32768);
    if (text.includes('NXA_WEBVM_READY installed')) finish(null);
    else if (text.includes('NXA_WEBVM_READY failed')) finish(new Error('guest installer failed'));
  };
  return { feed, promise };
}

async function fetchPackage(pkg) {
  const response = await fetch(pkg.url);
  if (!response.ok) throw new Error(`package download failed: HTTP ${response.status}`);
  const bytes = new Uint8Array(await response.arrayBuffer());
  if (bytes.length !== pkg.bytes) throw new Error(`package size mismatch: ${bytes.length} != ${pkg.bytes}`);
  const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));
  if (hexOf(digest) !== pkg.sha256) throw new Error('package sha256 mismatch');
  return { bytes, digest };
}

function validateRequestMessage(message) {
  if (!message || typeof message !== 'object') throw new Error('invalid request message');
  const id = message.id;
  if (typeof id !== 'string' || id.length === 0 || id.length > 64) throw new Error('invalid request id');
  const request = message.request;
  if (!request || typeof request !== 'object' || Array.isArray(request)) throw new Error('invalid request');
  let port = request.port ?? null;
  if (port !== null) {
    if (!Number.isInteger(port) || port < 1 || port > 65535) throw new Error('guest port not allowed');
    if (!allowedPorts.has(port)) throw new Error('guest port not allowed');
  }
  const guest = port !== null;
  const method = request.method;
  const methods = guest ? GUEST_PORT_PROXY.ALLOWED_METHODS : GUEST_PORT_PROXY.DEFAULT_METHODS;
  if (typeof method !== 'string' || !methods.includes(method)) throw new Error('method not allowed');
  const path = request.path;
  if (typeof path !== 'string' || path.length === 0 || path.length > GUEST_PORT_PROXY.MAX_PATH_BYTES
      || path[0] !== '/' || /[\r\n\0 ]/.test(path)) {
    throw new Error('invalid path');
  }
  const headers = request.headers ?? {};
  if (!headers || typeof headers !== 'object' || Array.isArray(headers)) throw new Error('invalid headers');
  const entries = Object.entries(headers);
  if (entries.length > GUEST_PORT_PROXY.MAX_HEADERS) throw new Error('too many headers');
  const cleanHeaders = {};
  const forbidden = new Set([
    'host', 'connection', 'content-length', 'transfer-encoding', 'upgrade',
    'proxy-connection', 'keep-alive', 'proxy-authorization',
  ]);
  for (const [rawName, rawValue] of entries) {
    const name = String(rawName).toLowerCase();
    if (!/^[!#$%&'*+.^_`|~0-9a-z-]+$/.test(name) || name.length > 128) throw new Error('invalid header name');
    if (forbidden.has(name)) throw new Error(`forbidden header: ${name}`);
    if (typeof rawValue !== 'string' || rawValue.length > GUEST_PORT_PROXY.MAX_HEADER_VALUE_BYTES
        || /[\r\n\0]/.test(rawValue)) {
      throw new Error('invalid header value');
    }
    cleanHeaders[name] = rawValue;
  }
  let body;
  try {
    body = request.body === undefined ? new Uint8Array(0) : toBytes(request.body);
  } catch {
    throw new Error('invalid request body');
  }
  if (body.length > GUEST_PORT_PROXY.MAX_REQUEST_BYTES) throw new Error('request too large');
  if ((method === 'GET' || method === 'HEAD') && body.length > 0) throw new Error('request body not allowed');
  return { id, port, guest, method, path, headers: cleanHeaders, body };
}

function activeGuestCount() {
  let count = 0;
  for (const entry of active.values()) if (entry.guest) count += 1;
  return count;
}

function handleRequest(message) {
  const id = typeof message?.id === 'string' && message.id.length <= 64 ? message.id : '';
  let request;
  try {
    request = validateRequestMessage(message);
  } catch (error) {
    post({ type: 'response.error', id: id || 'unknown', message: sanitizeError(error) });
    return;
  }
  if (!ready || !web) {
    post({ type: 'response.error', id: request.id, message: 'guest is not ready' });
    return;
  }
  if (active.has(request.id)) {
    post({ type: 'response.error', id: request.id, message: 'duplicate request id' });
    return;
  }
  if (active.size >= GUEST_PORT_PROXY.MAX_TOTAL_STREAMS) {
    post({ type: 'response.error', id: request.id, message: 'too many streams' });
    return;
  }
  if (request.guest && activeGuestCount() >= GUEST_PORT_PROXY.MAX_CONCURRENT_STREAMS) {
    post({ type: 'response.error', id: request.id, message: 'too many guest streams' });
    return;
  }
  const entry = { guest: request.guest, cancelled: false, stream: null };
  active.set(request.id, entry);
  runRequest(request, entry);
}

async function runRequest(request, entry) {
  try {
    const stream = await web.openStream(request.method, request.path, request.body, request.headers, {
      port: request.port,
    });
    entry.stream = stream;
    if (entry.cancelled) {
      await stream.cancel().catch(() => {});
      post({ type: 'response.cancelled', id: request.id });
      return;
    }
    const status = await stream.status(30000);
    if (entry.cancelled) {
      await stream.cancel().catch(() => {});
      post({ type: 'response.cancelled', id: request.id });
      return;
    }
    if (stream.headerBytes.length > GUEST_PORT_PROXY.MAX_RESPONSE_HEADER_BYTES
        || Object.keys(stream.headers).length > 128) {
      throw new Error('response headers too large');
    }
    let responseBytes = 0;
    post({ type: 'response.head', id: request.id, status, headers: stream.headers });
    for (;;) {
      let chunk;
      try {
        chunk = await stream.readBodyChunk(30000);
      } catch (error) {
        if (error instanceof ChannelTimeoutError) continue;
        throw error;
      }
      if (entry.cancelled) {
        post({ type: 'response.cancelled', id: request.id });
        return;
      }
      if (chunk === null) {
        post({ type: 'response.end', id: request.id });
        return;
      }
      if (chunk.length === 0) continue;
      responseBytes += chunk.length;
      if (responseBytes > GUEST_PORT_PROXY.MAX_RESPONSE_BYTES) {
        await stream.cancel().catch(() => {});
        throw new Error('response too large');
      }
      const copy = chunk.slice();
      post({ type: 'response.chunk', id: request.id, data: copy }, [copy.buffer]);
    }
  } catch (error) {
    if (entry.cancelled) post({ type: 'response.cancelled', id: request.id });
    else post({ type: 'response.error', id: request.id, message: sanitizeError(error) });
  } finally {
    active.delete(request.id);
  }
}

function handleCancel(message) {
  const id = typeof message?.id === 'string' ? message.id : '';
  const entry = active.get(id);
  if (!entry) return;
  entry.cancelled = true;
  if (entry.stream) entry.stream.cancel().catch(() => {});
}

function handleMainMessage(event) {
  const message = event.data;
  if (!message || typeof message !== 'object') return;
  if (message.type === 'request.start') handleRequest(message);
  else if (message.type === 'request.cancel') handleCancel(message);
  else if (message.type === 'shutdown') {
    try {
      if (providerHost) providerHost.close();
    } catch {}
    try {
      if (vm) vm.destroy();
    } catch {}
    self.close();
  }
}

async function boot(inputConfig) {
  config = validateConfig(inputConfig);
  allowedPorts = new Set(config.allowedPorts);
  postStatus('booting');
  const packagePromise = fetchPackage(config.package);
  const v86Module = await import(config.v86.moduleUrl);
  const V86 = v86Module.V86;
  if (typeof V86 !== 'function') throw new Error('v86 module did not export V86');
  const marker = makeSerialMarker();
  const installer = makeInstallerChannel();
  vm = new V86({
    wasm_path: config.v86.wasmUrl,
    bios: { url: config.v86.biosUrl },
    vga_bios: { url: config.v86.vgaBiosUrl },
    bzimage: { url: config.kernelUrl },
    initrd: { url: config.initrdUrl },
    cmdline: config.cmdline,
    memory_size: config.memoryBytes,
    vga_memory_size: config.vgaMemoryBytes,
    autostart: true,
    serial_console: { type: 'none' },
    virtio_console: { type: 'none' },
    disable_keyboard: true,
    disable_mouse: true,
    disable_speaker: true,
  });
  vm.add_listener('serial0-output-byte', (byte) => marker.feed(byte));
  let port0Sink = (bytes) => installer.feed(bytes);
  vm.add_listener('virtio-console0-output-bytes', (bytes) => {
    port0Sink(bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes));
  });
  web = new WebChannel(async (frame) => {
    vm.bus.send('virtio-console3-input-bytes', frame);
    await delay(0);
  });
  vm.add_listener('virtio-console3-output-bytes', (bytes) => {
    web.feed(bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes));
  });
  const pkg = await packagePromise;
  postStatus('installing', { guestBuildId: config.guestBuildId });
  await installOverChannel({
    send: async (bytes) => {
      vm.bus.send('virtio-console0-input-bytes', bytes);
      await delay(0);
    },
    readFrame: installer.readFrame,
    packageBytes: pkg.bytes,
    buildId: config.guestBuildId,
    digest: pkg.digest,
    timeoutMs: config.installTimeoutMs,
  });
  providerHost = createProviderBridgeHost({
    mode: config.providerBridge.mode,
    allowedOrigins: config.providerBridge.allowedOrigins,
    generation: config.generation,
    sendFrame: async (frame) => {
      vm.bus.send('virtio-console0-input-bytes', frame);
      await delay(0);
    },
  });
  port0Sink = (bytes) => providerHost.feed(bytes);
  let bootTimer = null;
  try {
    await Promise.race([
      marker.promise,
      new Promise((_, reject) => {
        bootTimer = setTimeout(() => reject(new Error('timed out waiting for guest boot marker')), config.bootTimeoutMs);
      }),
    ]);
  } finally {
    if (bootTimer) clearTimeout(bootTimer);
  }
  ready = true;
  postStatus('ready', { guestBuildId: config.guestBuildId });
}

self.onmessage = (event) => {
  if (port) return;
  const message = event.data;
  if (!message || message.type !== 'init' || !(message.port instanceof MessagePort)) return;
  port = message.port;
  port.onmessage = handleMainMessage;
  if (typeof port.start === 'function') port.start();
  const generation = typeof message.config?.generation === 'string' ? message.config.generation : '';
  post({
    type: 'hello',
    version: GUEST_PORT_PROXY.RPC_VERSION,
    protocolVersion: GUEST_PORT_PROXY.PROTOCOL_VERSION,
    generation,
    capabilities: ['guest-port-proxy'],
  });
  boot(message.config).catch((error) => failConnection(error));
};
