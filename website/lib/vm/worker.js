// Web Worker VM host for the browser demo. Runs v86 off the main thread and
// exposes a MessagePort RPC for streaming guest-port HTTP/SSE requests. The
// worker validates the sender's generation, target port allowlist, method,
// headers, path and size before forwarding through the hvc3 guest channel.

import {
  ChannelTimeoutError,
  PtyChannel,
  WebChannel,
  toBytes,
  MAX_WORKSPACE_BYTES,
} from './guest-channels.js';
import { Decoder, installOverChannel } from './installer-protocol.js';
import { GUEST_PORT_PROXY } from './guest-port-limits.js';
import { createProviderBridgeHost } from './provider-bridge-host.js';
import {
  CheckpointError,
  CheckpointStore,
  normalizeConfigIdentity,
} from '../storage/checkpoint-store.js';

let port = null;
let config = null;
let vm = null;
let web = null;
let providerHost = null;
let ready = false;
let active = new Map();
let allowedPorts = new Set();
let ptys = new Map();
let checkpointStore = null;
let checkpointIdentity = null;
let checkpointStatus = {
  enabled: false,
  writable: false,
  state: 'disabled',
  storage: null,
  namespace: null,
  pointer: { current: null, previous: null },
  generations: [],
  pendingWorkspaceRecovery: false,
  lastSave: null,
  error: null,
};
let checkpointDirty = false;
let checkpointCapture = false;
let checkpointSaving = false;
let checkpointTimer = null;
let port0Sink = null;
let saveChain = Promise.resolve();
let checkpointPreviousOverride = null;
let pendingWorkspaceRecovery = null;
let incompatibleGenerationId = null;
let shuttingDown = false;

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
  const workspaceInstructions = input.workspaceInstructions;
  if (workspaceInstructions !== undefined && (typeof workspaceInstructions !== 'string'
      || !workspaceInstructions.trim() || workspaceInstructions.includes('\0')
      || new TextEncoder().encode(workspaceInstructions).length > 8192)) {
    throw new Error('invalid workspace instructions');
  }
  const checkpointInput = input.checkpoint ?? {};
  if (!checkpointInput || typeof checkpointInput !== 'object' || Array.isArray(checkpointInput)) {
    throw new Error('invalid checkpoint config');
  }
  const checkpointEnabled = checkpointInput.enabled ?? true;
  if (typeof checkpointEnabled !== 'boolean') throw new Error('invalid checkpoint enabled flag');
  const checkpointNamespace = checkpointInput.namespace ?? 'default';
  if (typeof checkpointNamespace !== 'string' || !/^[A-Za-z0-9._-]{1,64}$/.test(checkpointNamespace)) {
    throw new Error('invalid checkpoint namespace');
  }
  const checkpointAutoSaveMs = checkpointInput.autoSaveMs ?? 60000;
  if (!Number.isInteger(checkpointAutoSaveMs) || checkpointAutoSaveMs < 0
      || checkpointAutoSaveMs > 600000 || (checkpointAutoSaveMs > 0 && checkpointAutoSaveMs < 200)) {
    throw new Error('invalid checkpoint autosave interval');
  }
  const checkpointMaxGenerations = checkpointInput.maxGenerations ?? 2;
  if (!Number.isInteger(checkpointMaxGenerations) || checkpointMaxGenerations < 2 || checkpointMaxGenerations > 4) {
    throw new Error('invalid checkpoint generation limit');
  }
  const recoverWorkspaceOnMismatch = checkpointInput.recoverWorkspaceOnMismatch ?? false;
  if (typeof recoverWorkspaceOnMismatch !== 'boolean') throw new Error('invalid checkpoint recovery flag');
  const saveInitial = checkpointInput.saveInitial ?? true;
  if (typeof saveInitial !== 'boolean') throw new Error('invalid checkpoint initial-save flag');
  return {
    protocolVersion: input.protocolVersion,
    generation: input.generation,
    guestBuildId: input.guestBuildId,
    workspaceInstructions,
    v86: {
      moduleUrl: resolveUrl(input.v86.moduleUrl, 'v86.moduleUrl'),
      wasmUrl: resolveUrl(input.v86.wasmUrl, 'v86.wasmUrl'),
      biosUrl: resolveUrl(input.v86.biosUrl, 'v86.biosUrl'),
      vgaBiosUrl: resolveUrl(input.v86.vgaBiosUrl, 'v86.vgaBiosUrl'),
    },
    kernelUrl: resolveUrl(input.kernelUrl, 'kernelUrl'),
    initrdUrl: resolveUrl(input.initrdUrl, 'initrdUrl'),
    kernelSha256: typeof input.kernelSha256 === 'string' && /^[0-9a-f]{64}$/i.test(input.kernelSha256)
      ? input.kernelSha256.toLowerCase() : null,
    initrdSha256: typeof input.initrdSha256 === 'string' && /^[0-9a-f]{64}$/i.test(input.initrdSha256)
      ? input.initrdSha256.toLowerCase() : null,
    package: {
      url: resolveUrl(input.package.url, 'package.url'),
      fallbackUrl: input.package.fallbackUrl === undefined
        ? null
        : resolveUrl(input.package.fallbackUrl, 'package.fallbackUrl'),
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
    checkpoint: {
      enabled: checkpointEnabled,
      namespace: checkpointNamespace,
      autoSaveMs: checkpointAutoSaveMs,
      maxGenerations: checkpointMaxGenerations,
      recoverWorkspaceOnMismatch,
      saveInitial,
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

// Version the download, not the checkpoint identity (which already includes the hashes).
function assetUrl(url, digest) {
  const asset = new URL(url);
  if (digest && asset.pathname.startsWith('/webvm-assets/')) asset.searchParams.set('sha256', digest);
  return asset.href;
}

// Linux unpacks concatenated initramfs archives in order. Append one fixed
// newc file before /init starts either nxa process. Never overlay a checkpoint.
async function bootInitrd(url, instructions) {
  const response = await fetch(url);
  if (!response.ok) throw new Error(`initrd download failed: HTTP ${response.status}`);
  const image = new Uint8Array(await response.arrayBuffer());
  const encoder = new TextEncoder();
  function record(name, mode, content) {
    // newc uses 13 eight-digit hex fields. Pad the NUL-terminated pathname
    // (including the 110-byte header) and file data separately to four bytes.
    const fields = [1, mode, 0, 0, 1, 0, content.length, 0, 0, 0, 0, name.length + 1, 0];
    const header = '070701' + fields.map((n) => n.toString(16).padStart(8, '0')).join('');
    const offset = Math.ceil((header.length + name.length + 1) / 4) * 4;
    const bytes = new Uint8Array(offset + Math.ceil(content.length / 4) * 4);
    bytes.set(encoder.encode(header + name));
    bytes.set(content, offset);
    return bytes;
  }
  const rules = record('workspace/AGENTS.md', 0o100644, encoder.encode(instructions));
  const trailer = record('TRAILER!!!', 0, new Uint8Array());
  const start = Math.ceil(image.length / 4) * 4;
  const combined = new Uint8Array(start + rules.length + trailer.length);
  combined.set(image);
  combined.set(rules, start);
  combined.set(trailer, start + rules.length);
  return combined.buffer;
}

async function fetchPackageAt(pkg, url) {
  // LAN HTTP previews lack Web Crypto. Require Fetch integrity there; the
  // guest installer independently hashes the received bytes in both modes.
  let request = assetUrl(url, pkg.sha256);
  let digest;
  if (!globalThis.crypto?.subtle) {
    digest = Uint8Array.from(pkg.sha256.match(/../g), (pair) => parseInt(pair, 16));
    const integrity = `sha256-${btoa(String.fromCharCode(...digest))}`;
    request = new Request(request, { integrity });
    if (request.integrity !== integrity) throw new Error('Package verification requires HTTPS or localhost in this browser.');
  }
  const response = await fetch(request);
  if (!response.ok) throw new Error(`package download failed: HTTP ${response.status}`);
  const bytes = new Uint8Array(await response.arrayBuffer());
  if (bytes.length !== pkg.bytes) throw new Error(`package size mismatch: ${bytes.length} != ${pkg.bytes}`);
  if (!digest) {
    digest = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));
    if (hexOf(digest) !== pkg.sha256) throw new Error('package sha256 mismatch');
  }
  return { bytes, digest };
}

async function fetchPackage(pkg) {
  try {
    return await fetchPackageAt(pkg, pkg.url);
  } catch (error) {
    if (!pkg.fallbackUrl || pkg.fallbackUrl === pkg.url) throw error;
    return fetchPackageAt(pkg, pkg.fallbackUrl);
  }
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
  if (checkpointCapture) {
    post({ type: 'response.error', id: request.id, message: 'checkpoint save in progress' });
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
  markCheckpointDirty();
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

function checkpointSummary() {
  return {
    enabled: Boolean(config?.checkpoint?.enabled),
    writable: Boolean(checkpointStore),
    state: checkpointStatus.state,
    storage: checkpointStatus.storage,
    namespace: checkpointStatus.namespace,
    pointer: checkpointStatus.pointer,
    generations: checkpointStatus.generations,
    pendingWorkspaceRecovery: Boolean(pendingWorkspaceRecovery),
    incompatibleGenerationId,
    lastSave: checkpointStatus.lastSave,
    error: checkpointStatus.error,
  };
}

async function refreshCheckpointSummary() {
  if (checkpointStore) {
    try {
      const description = await checkpointStore.describe();
      checkpointStatus.storage = description.storage;
      checkpointStatus.pointer = description.pointer;
      checkpointStatus.generations = description.generations;
    } catch (error) {
      checkpointStatus.error = sanitizeError(error);
    }
  }
  return checkpointSummary();
}

function postCheckpoint(state, detail = {}) {
  post({ type: 'checkpoint', state, ...detail });
}

function markCheckpointDirty() {
  if (checkpointStore && !shuttingDown) checkpointDirty = true;
}

function withTimeout(promise, ms, label) {
  let timer = null;
  return Promise.race([
    Promise.resolve(promise),
    new Promise((_, reject) => {
      timer = setTimeout(() => {
        const error = new Error(`${label} timed out`);
        error.name = 'TimeoutError';
        reject(error);
      }, ms);
    }),
  ]).finally(() => {
    if (timer) clearTimeout(timer);
  });
}

function ensurePty(channel) {
  if (channel !== 1 && channel !== 2) throw new CheckpointError('invalid', 'invalid PTY channel');
  let pty = ptys.get(channel);
  if (!pty) {
    pty = new PtyChannel(async (frame) => {
      if (!vm) throw new Error('VM is not ready');
      vm.bus.send(`virtio-console${channel}-input-bytes`, frame);
      await delay(0);
    });
    pty.onOutput = (payload) => {
      const copy = payload.slice();
      post({ type: 'pty.output', channel, data: copy }, [copy.buffer]);
    };
    pty.onExit = (code) => post({ type: 'pty.exit', channel, code });
    pty.onError = (message) => post({ type: 'pty.error', channel, message });
    ptys.set(channel, pty);
  }
  return pty;
}

function preparePtys() {
  ptys = new Map();
  ensurePty(1);
  ensurePty(2);
}

function destroyVm() {
  for (const entry of active.values()) {
    entry.cancelled = true;
    if (entry.stream) entry.stream.cancel().catch(() => {});
  }
  active.clear();
  try {
    if (providerHost) providerHost.close();
  } catch {}
  providerHost = null;
  try {
    if (vm) vm.destroy();
  } catch {}
  vm = null;
  web = null;
  port0Sink = null;
  ptys = new Map();
  ready = false;
}

function waitForEmulatorLoaded(instance, timeoutMs) {
  return new Promise((resolve, reject) => {
    let settled = false;
    let timer = null;
    const done = () => {
      if (settled) return;
      settled = true;
      if (timer) clearTimeout(timer);
      resolve();
    };
    instance.add_listener('emulator-loaded', done);
    timer = setTimeout(() => {
      if (settled) return;
      settled = true;
      reject(new Error('timed out waiting for emulator load'));
    }, timeoutMs);
  });
}

function makeWebChannel() {
  return new WebChannel(async (frame) => {
    if (!vm) throw new Error('VM is not ready');
    vm.bus.send('virtio-console3-input-bytes', frame);
    await delay(0);
  });
}

function makeProviderHost() {
  return createProviderBridgeHost({
    mode: config.providerBridge.mode,
    allowedOrigins: config.providerBridge.allowedOrigins,
    generation: config.generation,
    sendFrame: async (frame) => {
      if (!vm) throw new Error('VM is not ready');
      vm.bus.send('virtio-console0-input-bytes', frame);
      await delay(0);
    },
  });
}

function attachVmListeners(instance, marker = null) {
  if (marker) instance.add_listener('serial0-output-byte', (byte) => marker.feed(byte));
  instance.add_listener('virtio-console0-output-bytes', (bytes) => {
    if (port0Sink) port0Sink(bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes));
  });
  for (const port of [1, 2]) {
    instance.add_listener(`virtio-console${port}-output-bytes`, (bytes) => {
      const pty = ptys.get(port);
      if (pty) pty.feed(bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes));
    });
  }
  instance.add_listener('virtio-console3-output-bytes', (bytes) => {
    if (web) web.feed(bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes));
  });
}

function vmOptions(autostart) {
  return {
    wasm_path: config.v86.wasmUrl,
    bios: { url: config.v86.biosUrl },
    vga_bios: { url: config.v86.vgaBiosUrl },
    bzimage: { url: assetUrl(config.kernelUrl, config.kernelSha256) },
    initrd: { url: assetUrl(config.initrdUrl, config.initrdSha256) },
    cmdline: config.cmdline,
    memory_size: config.memoryBytes,
    vga_memory_size: config.vgaMemoryBytes,
    autostart,
    serial_console: { type: 'none' },
    virtio_console: { type: 'none' },
    disable_keyboard: true,
    disable_mouse: true,
    disable_speaker: true,
  };
}

async function setupCheckpoint() {
  if (!config.checkpoint.enabled || !globalThis.crypto?.subtle || !globalThis.navigator?.locks) {
    checkpointStatus = {
      ...checkpointStatus,
      enabled: false,
      writable: false,
      state: 'disabled',
      namespace: null,
      storage: null,
      error: null,
    };
    return null;
  }
  checkpointIdentity = normalizeConfigIdentity(config);
  checkpointStatus.enabled = true;
  checkpointStatus.namespace = config.checkpoint.namespace;
  try {
    checkpointStore = await CheckpointStore.open({ namespace: config.checkpoint.namespace });
    const acquired = await checkpointStore.acquireWriterLock();
    checkpointStatus.storage = checkpointStore.storageKind;
    if (!acquired) {
      checkpointStatus.writable = false;
      checkpointStatus.state = 'locked';
      checkpointStatus.error = checkpointStore.lockError?.message ?? 'workspace is open in another tab';
      postCheckpoint('locked', { message: checkpointStatus.error });
      await checkpointStore.close();
      checkpointStore = null;
      return null;
    }
    checkpointStatus.writable = true;
    const removed = await checkpointStore.cleanupOrphans();
    checkpointStatus.clearedOrphans = removed.length;
    const load = await checkpointStore.loadCurrent(checkpointIdentity);
    if (load.status === 'incompatible') {
      incompatibleGenerationId = load.generationId;
      if (load.workspaceBytes) pendingWorkspaceRecovery = load.workspaceBytes;
      checkpointStatus.state = 'incompatible';
      postCheckpoint('incompatible', {
        generationId: load.generationId,
        workspaceAvailable: Boolean(load.workspaceBytes),
      });
    } else if (load.status === 'corrupt') {
      checkpointStatus.state = 'corrupt';
      checkpointStatus.error = load.error;
      postCheckpoint('corrupt', { message: load.error });
    } else if (load.status === 'empty') {
      checkpointStatus.state = 'fresh';
    }
    await refreshCheckpointSummary();
    return load;
  } catch (error) {
    checkpointStatus.writable = false;
    checkpointStatus.state = 'unavailable';
    checkpointStatus.error = sanitizeError(error);
    postCheckpoint('unavailable', { message: checkpointStatus.error });
    if (checkpointStore) {
      try { await checkpointStore.close(); } catch {}
      checkpointStore = null;
    }
    return null;
  }
}

function stopCheckpointTimer() {
  if (checkpointTimer) {
    clearInterval(checkpointTimer);
    checkpointTimer = null;
  }
}

// Only run on a pristine boot, before importing any user workspace. Keep the
// image's stock welcome page out of the way of create-only file operations.
async function prepareDemoSite() {
  const shell = ensurePty(2);
  const output = shell.onOutput;
  shell.onOutput = null;
  try {
    await shell.attach(15000);
    const stock = '890ae337f0c8547b2ac73e6b4da11c67e30e320fde94ff367e6b228cd7b18210';
    await shell.line(
      `( f=/workspace/site/index.html; if [ -f "$f" ] && [ ! -L "$f" ] && ` +
      `[ "$(sha256sum < "$f" | cut -d' ' -f1)" = "${stock}" ]; then ` +
      `mv "$f" /tmp/nxa-welcome.html || exit 1; fi ) && printf '__NXA_SITE_%s__\\n' READY`,
    );
    await shell.waitFor('__NXA_SITE_READY__', 10000);
  } finally {
    await shell.detach();
    shell.takeAvailable();
    shell.clearOutputHistory();
    shell.onOutput = output;
  }
  // Leave a clean interactive prompt buffered for the first Shell attachment.
  await shell.line('exec /bin/sh -l');
}

function startCheckpointTimer() {
  stopCheckpointTimer();
  if (!config.checkpoint.enabled || !checkpointStore || config.checkpoint.autoSaveMs <= 0) return;
  checkpointTimer = setInterval(() => {
    if (!ready || !checkpointDirty || checkpointSaving || checkpointCapture || shuttingDown) return;
    enqueueSave({ automatic: true }).catch(() => {});
  }, config.checkpoint.autoSaveMs);
}

async function startFreshVm(V86) {
  postStatus('booting');
  const options = vmOptions(true);
  if (config.workspaceInstructions) {
    options.initrd = { buffer: await bootInitrd(options.initrd.url, config.workspaceInstructions) };
  }
  const packagePromise = fetchPackage(config.package);
  const marker = makeSerialMarker();
  const installer = makeInstallerChannel();
  preparePtys();
  port0Sink = (bytes) => installer.feed(bytes);
  vm = new V86(options);
  web = makeWebChannel();
  attachVmListeners(vm, marker);
  const pkg = await packagePromise;
  postStatus('installing', { guestBuildId: config.guestBuildId });
  await installOverChannel({
    send: async (bytes) => {
      if (!vm) throw new Error('VM is not ready');
      vm.bus.send('virtio-console0-input-bytes', bytes);
      await delay(0);
    },
    readFrame: installer.readFrame,
    packageBytes: pkg.bytes,
    buildId: config.guestBuildId,
    digest: pkg.digest,
    timeoutMs: config.installTimeoutMs,
  });
  providerHost = makeProviderHost();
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
}

async function startRestoredVm(V86, load) {
  postStatus('restoring', {
    guestBuildId: config.guestBuildId,
    generationId: load.generationId,
    recovered: load.status === 'recovered',
  });
  preparePtys();
  vm = new V86(vmOptions(false));
  web = makeWebChannel();
  attachVmListeners(vm, null);
  providerHost = makeProviderHost();
  port0Sink = (bytes) => providerHost.feed(bytes);
  const loaded = waitForEmulatorLoaded(vm, 30000);
  await loaded;
  const state = load.stateBytes instanceof ArrayBuffer
    ? load.stateBytes
    : load.stateBytes.buffer.slice(load.stateBytes.byteOffset, load.stateBytes.byteOffset + load.stateBytes.byteLength);
  await vm.restore_state(state);
  await vm.run();
  const response = await web.request('GET', '/health', new Uint8Array(0), {}, 15000);
  if (response.status !== 200) throw new Error('restored guest health check failed');
}

async function performSave({ automatic = false, initial = false } = {}) {
  if (!checkpointStore) {
    const code = checkpointStatus.state === 'locked' ? 'locked' : 'unavailable';
    return { ok: false, code, message: checkpointStatus.error ?? 'checkpoint storage is unavailable', automatic, initial };
  }
  if (!ready || !vm || !web) {
    return { ok: false, code: 'not-ready', message: 'guest is not ready', automatic, initial };
  }
  checkpointSaving = true;
  checkpointCapture = true;
  postCheckpoint('saving', { automatic, initial });
  const started = performance.now();
  let workspaceBytes = null;
  let stateBuffer = null;
  let pausedMs = null;
  let pauseStarted = null;
  try {
    workspaceBytes = await web.exportWorkspace({ timeoutMs: 15000 });
    if (!(workspaceBytes instanceof Uint8Array)) workspaceBytes = toBytes(workspaceBytes);
    if (workspaceBytes.byteLength > MAX_WORKSPACE_BYTES) throw new CheckpointError('limit', 'workspace archive is too large');
    pauseStarted = performance.now();
    await withTimeout(vm.stop(), 5000, 'VM pause');
    try {
      stateBuffer = await withTimeout(vm.save_state(), 30000, 'VM snapshot');
    } finally {
      try { await withTimeout(vm.run(), 5000, 'VM resume'); } catch {}
      pausedMs = performance.now() - pauseStarted;
    }
  } catch (error) {
    checkpointCapture = false;
    checkpointSaving = false;
    const result = {
      ok: false,
      code: error instanceof CheckpointError ? error.code : error?.name === 'TimeoutError' ? 'timeout' : 'capture-failed',
      message: sanitizeError(error),
      automatic,
      initial,
    };
    checkpointStatus.lastSave = result;
    postCheckpoint('error', result);
    return result;
  } finally {
    checkpointCapture = false;
  }
  try {
    const staged = await checkpointStore.stageGeneration({
      identity: checkpointIdentity,
      stateBytes: stateBuffer,
      workspaceBytes,
      metadata: { automatic, initial, guestBuildId: config.guestBuildId },
    });
    let committed;
    try {
      committed = await checkpointStore.commitGeneration(staged, {
        previousId: checkpointPreviousOverride,
        maxGenerations: config.checkpoint.maxGenerations,
      });
    } catch (error) {
      await checkpointStore.discardStaged(staged).catch(() => {});
      throw error;
    }
    checkpointPreviousOverride = null;
    checkpointDirty = false;
    const result = {
      ok: true,
      generationId: committed.id,
      createdAt: committed.createdAt ?? null,
      stateBytes: committed.state.bytes,
      workspaceBytes: committed.workspace.bytes,
      copyBytes: stateBuffer.byteLength + workspaceBytes.byteLength,
      stateSha256: committed.state.sha256,
      workspaceSha256: committed.workspace.sha256,
      pausedMs: Math.round(pausedMs ?? 0),
      totalMs: Math.round(performance.now() - started),
      storage: checkpointStore.storageKind,
      automatic,
      initial,
    };
    checkpointStatus.lastSave = result;
    await refreshCheckpointSummary();
    postCheckpoint('saved', result);
    return result;
  } catch (error) {
    const result = {
      ok: false,
      code: error instanceof CheckpointError ? error.code : 'save-failed',
      message: sanitizeError(error),
      automatic,
      initial,
    };
    checkpointStatus.lastSave = result;
    checkpointStatus.error = result.message;
    postCheckpoint('error', result);
    return result;
  } finally {
    checkpointSaving = false;
  }
}

function enqueueSave(options) {
  const task = () => performSave(options);
  const next = saveChain.then(task, task);
  saveChain = next.catch(() => {});
  return next;
}

async function resetDemoState() {
  if (!config.checkpoint.enabled) throw new CheckpointError('disabled', 'checkpoints are disabled');
  if (!checkpointStore) {
    const code = checkpointStatus.state === 'locked' ? 'locked' : 'unavailable';
    throw new CheckpointError(code, checkpointStatus.error ?? 'checkpoint storage is unavailable');
  }
  stopCheckpointTimer();
  await saveChain.catch(() => {});
  await checkpointStore.reset();
  await checkpointStore.releaseWriterLock();
  await checkpointStore.close();
  checkpointStore = null;
  checkpointDirty = false;
  pendingWorkspaceRecovery = null;
  incompatibleGenerationId = null;
  checkpointPreviousOverride = null;
  checkpointStatus.pointer = { current: null, previous: null };
  checkpointStatus.generations = [];
  shutdownVm();
  checkpointStatus.state = 'reset';
  checkpointStatus.error = null;
  checkpointStatus.lastSave = null;
  postCheckpoint('reset', {});
  return { ok: true, namespace: config.checkpoint.namespace };
}

function shutdownVm() {
  stopCheckpointTimer();
  let firstError = null;
  for (const [id, entry] of active) {
    post({ type: 'response.error', id, message: 'guest has been shut down' });
    entry.cancelled = true;
    if (entry.stream) entry.stream.cancel().catch(() => {});
  }
  active.clear();
  try {
    if (providerHost) providerHost.close();
  } catch (error) {
    firstError = firstError ?? error;
  }
  providerHost = null;
  try {
    if (vm) vm.destroy();
  } catch (error) {
    firstError = firstError ?? error;
  }
  vm = null;
  web = null;
  port0Sink = null;
  ptys = new Map();
  ready = false;
  return firstError;
}

function shutdownWorker() {
  shuttingDown = true;
  shutdownVm();
  if (checkpointStore) {
    checkpointStore.close().catch(() => {});
    checkpointStore = null;
  }
  self.close();
}

async function handleControl(message) {
  const id = message.id;
  try {
    let value;
    if (message.type === 'checkpoint.status') {
      value = await refreshCheckpointSummary();
    } else if (message.type === 'checkpoint.save') {
      value = await enqueueSave({ automatic: Boolean(message.automatic) });
    } else if (message.type === 'checkpoint.reset') {
      value = await resetDemoState();
    } else if (message.type === 'checkpoint.markDirty') {
      markCheckpointDirty();
      value = { dirty: checkpointDirty };
    } else if (message.type === 'checkpoint.recoverWorkspace') {
      if (!pendingWorkspaceRecovery) throw new CheckpointError('unavailable', 'no recovered workspace is available');
      if (!ready || !web) throw new CheckpointError('not-ready', 'guest is not ready');
      const bytes = pendingWorkspaceRecovery;
      await web.importWorkspace(bytes, { timeoutMs: 20000 });
      pendingWorkspaceRecovery = null;
      markCheckpointDirty();
      value = { bytes: bytes.byteLength };
      postCheckpoint('workspace-recovered', { bytes: bytes.byteLength });
    } else if (message.type === 'workspace.export') {
      if (!ready || !web) throw new CheckpointError('not-ready', 'guest is not ready');
      const archive = await web.exportWorkspace({ timeoutMs: 20000 });
      value = { archive };
    } else if (message.type === 'workspace.import') {
      if (!ready || !web) throw new CheckpointError('not-ready', 'guest is not ready');
      const bytes = toBytes(message.archive);
      if (bytes.byteLength > MAX_WORKSPACE_BYTES) throw new CheckpointError('limit', 'workspace archive is too large');
      await web.importWorkspace(bytes, { timeoutMs: 20000 });
      markCheckpointDirty();
      value = { bytes: bytes.byteLength };
    } else if (message.type === 'pty.attach') {
      if (!ready) throw new CheckpointError('not-ready', 'guest is not ready');
      const pty = ensurePty(message.channel);
      const size = await pty.attach(15000);
      if (['restored', 'recovered'].includes(checkpointStatus.state)) {
        // A new terminal is empty even when the guest still has the same dimensions.
        // Change the shell's width to redraw its input line without sending keystrokes.
        const { rows, cols } = size;
        pty.takeAvailable();
        if (message.channel === 2) {
          await pty.resize(rows, cols === 1 ? 2 : cols - 1);
        } else {
          await pty.resize(rows === 1 ? 2 : rows - 1, cols);
        }
        try {
          // Wait for a repaint so the guest doesn't coalesce the resizes.
          await pty.readAvailable(750);
        } finally {
          await pty.resize(rows, cols);
        }
      }
      value = size;
    } else if (message.type === 'pty.input') {
      if (!ready) throw new CheckpointError('not-ready', 'guest is not ready');
      if (checkpointCapture) throw new CheckpointError('busy', 'checkpoint save in progress');
      const bytes = toBytes(message.data);
      await ensurePty(message.channel).send(bytes);
      markCheckpointDirty();
      value = { bytes: bytes.byteLength };
    } else if (message.type === 'pty.resize') {
      if (!ready) throw new CheckpointError('not-ready', 'guest is not ready');
      if (!Number.isInteger(message.rows) || !Number.isInteger(message.cols)
          || message.rows < 1 || message.rows > 500 || message.cols < 1 || message.cols > 500) {
        throw new CheckpointError('invalid', 'invalid terminal size');
      }
      await ensurePty(message.channel).resize(message.rows, message.cols);
      value = { rows: message.rows, cols: message.cols };
    } else if (message.type === 'pty.detach') {
      if (ready) await ensurePty(message.channel).detach();
      value = { ok: true };
    } else {
      throw new CheckpointError('invalid', 'unknown control request');
    }
    post({ type: 'control.result', id, ok: true, value });
  } catch (error) {
    post({
      type: 'control.result',
      id,
      ok: false,
      error: {
        code: error instanceof CheckpointError ? error.code : typeof error?.code === 'string' ? error.code : 'error',
        message: sanitizeError(error),
      },
    });
  }
}

function handleMainMessage(event) {
  const message = event.data;
  if (!message || typeof message !== 'object') return;
  if (message.type === 'request.start') handleRequest(message);
  else if (message.type === 'request.cancel') handleCancel(message);
  else if (message.type === 'shutdown') shutdownWorker();
  else if (typeof message.type === 'string'
      && (message.type.startsWith('checkpoint.') || message.type.startsWith('workspace.') || message.type.startsWith('pty.'))) {
    handleControl(message);
  }
}

async function boot(inputConfig) {
  config = validateConfig(inputConfig);
  allowedPorts = new Set(config.allowedPorts);
  checkpointIdentity = normalizeConfigIdentity(config);
  postStatus('booting', { guestBuildId: config.guestBuildId });
  const v86Module = await import(config.v86.moduleUrl);
  const V86 = v86Module.V86;
  if (typeof V86 !== 'function') throw new Error('v86 module did not export V86');
  const load = await setupCheckpoint();
  let restored = false;
  if (load && (load.status === 'ok' || load.status === 'recovered')) {
    try {
      await startRestoredVm(V86, load);
      restored = true;
      if (load.status === 'recovered') await checkpointStore?.promoteRecovered(load.generationId);
      checkpointPreviousOverride = load.status === 'recovered' ? load.generationId : null;
      checkpointStatus.state = load.status === 'recovered' ? 'recovered' : 'restored';
      checkpointStatus.error = null;
      await refreshCheckpointSummary();
      postCheckpoint(load.status === 'recovered' ? 'recovered' : 'restored', {
        generationId: load.generationId,
        corruptGenerationId: load.corruptGenerationId ?? null,
      });
    } catch (error) {
      checkpointStatus.state = 'corrupt';
      checkpointStatus.error = sanitizeError(error);
      postCheckpoint('corrupt', { message: checkpointStatus.error });
      destroyVm();
    }
  }
  let initialCheckpoint = false;
  if (!restored) {
    await startFreshVm(V86);
    await prepareDemoSite();
    if (config.checkpoint.recoverWorkspaceOnMismatch && pendingWorkspaceRecovery) {
      try {
        const bytes = pendingWorkspaceRecovery;
        await web.importWorkspace(bytes, { timeoutMs: 20000 });
        pendingWorkspaceRecovery = null;
        checkpointDirty = true;
        postCheckpoint('workspace-recovered', { bytes: bytes.byteLength });
      } catch (error) {
        checkpointStatus.error = sanitizeError(error);
        postCheckpoint('error', { message: checkpointStatus.error, code: 'recovery-failed' });
      }
    }
    if (checkpointStatus.state === 'empty') checkpointStatus.state = 'fresh';
  }
  ready = true;
  // A first clean boot is saved automatically so return visits restore the
  // installed, ready guest directly instead of booting and installing again.
  if (!restored && checkpointStore && checkpointStatus.state === 'fresh'
      && checkpointStatus.pointer.current === null && config.checkpoint.saveInitial) {
    const initial = await enqueueSave({ automatic: true, initial: true });
    initialCheckpoint = Boolean(initial?.ok);
  }
  await refreshCheckpointSummary();
  startCheckpointTimer();
  postStatus('ready', {
    guestBuildId: config.guestBuildId,
    checkpoint: checkpointSummary(),
    initialCheckpoint,
  });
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
  boot(message.config).catch(async (error) => {
    failConnection(error);
    if (checkpointStore) {
      try { await checkpointStore.close(); } catch {}
      checkpointStore = null;
    }
  });
};
