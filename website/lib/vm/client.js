// Main-thread client for the VM worker. Creates a MessageChannel, performs a
// generation-bound hello handshake, and exposes streaming guest-port HTTP
// requests without ever touching the guest channel directly.

import { GUEST_PORT_PROXY } from './guest-port-limits.js';
import { toBytes } from './guest-channels.js';

function concatBytes(chunks) {
  let total = 0;
  for (const chunk of chunks) total += chunk.length;
  const output = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    output.set(chunk, offset);
    offset += chunk.length;
  }
  return output;
}

function randomGeneration() {
  if (globalThis.crypto?.randomUUID) return globalThis.crypto.randomUUID();
  return `gen-${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}`;
}

class ResponseStream {
  constructor(client, id) {
    this.client = client;
    this.id = id;
    this.status = 0;
    this.headers = {};
    this.chunks = [];
    this.waiters = [];
    this.done = false;
    this.cancelled = false;
    this.error = null;
    this.terminal = false;
    this._headSettled = false;
    this.head = new Promise((resolve, reject) => {
      this._headResolve = resolve;
      this._headReject = reject;
    });
  }

  _setHead(status, headers) {
    if (this._headSettled) return;
    this._headSettled = true;
    this.status = status;
    this.headers = headers ?? {};
    this._headResolve({ status, headers: this.headers });
  }

  _rejectHead(error) {
    if (this._headSettled) return;
    this._headSettled = true;
    this._headReject(error);
  }

  _pushChunk(data) {
    const chunk = data instanceof Uint8Array ? data : new Uint8Array(data);
    const waiter = this.waiters.shift();
    if (waiter) waiter.resolve(chunk);
    else this.chunks.push(chunk);
  }

  _finish(kind, message) {
    if (this.terminal) return;
    this.terminal = true;
    if (kind === 'error') {
      const error = new Error(message || 'request failed');
      this.error = error;
      this._rejectHead(error);
      if (this.waiters.length > 0 && this.chunks.length === 0) {
        for (const waiter of this.waiters.splice(0)) waiter.reject(error);
      }
      return;
    }
    this.done = true;
    if (kind === 'cancelled') {
      this.cancelled = true;
      this.chunks = [];
      this._rejectHead(new Error('request cancelled'));
    } else {
      this._rejectHead(new Error('stream ended before response headers'));
    }
    for (const waiter of this.waiters.splice(0)) waiter.resolve(null);
  }

  async read() {
    if (this.chunks.length > 0) return this.chunks.shift();
    if (this.error) throw this.error;
    if (this.done) return null;
    return new Promise((resolve, reject) => this.waiters.push({ resolve, reject }));
  }

  async collect() {
    const chunks = [];
    for (;;) {
      const chunk = await this.read();
      if (chunk === null) break;
      chunks.push(chunk);
    }
    return concatBytes(chunks);
  }

  async cancel() {
    if (this.done) return;
    this.client._send({ type: 'request.cancel', id: this.id });
  }
}

class ClientPty {
  constructor(client, channel) {
    this.client = client;
    this.channel = channel;
    this.rows = 24;
    this.cols = 80;
    this.decoder = new TextDecoder();
    this.text = '';
    this.onOutput = null;
    this.exitCode = null;
    this.error = null;
    this.waiters = [];
  }

  _append(bytes) {
    const text = this.decoder.decode(bytes, { stream: true });
    if (!text) return;
    this.text = (this.text + text).slice(-1024 * 1024);
    if (this.onOutput) {
      try { this.onOutput(text); } catch {}
    }
    this._wake();
  }

  _exit(code) {
    this.exitCode = code;
    this._wake();
  }

  _error(message) {
    this.error = message;
    this._wake();
  }

  _wake() {
    for (const waiter of [...this.waiters]) waiter.check();
  }

  _waitFailure(target) {
    if (this.error) return new Error(this.error);
    if (this.exitCode !== null) return new Error(`PTY exited (${this.exitCode}) before ${JSON.stringify(target)}`);
    return null;
  }

  waitFor(needle, timeoutMs = 10000) {
    const target = String(needle);
    if (this.text.includes(target)) return Promise.resolve(this.text);
    const failure = this._waitFailure(target);
    if (failure) return Promise.reject(failure);
    return new Promise((resolve, reject) => {
      const waiter = {};
      const cleanup = () => {
        clearTimeout(waiter.timer);
        const index = this.waiters.indexOf(waiter);
        if (index >= 0) this.waiters.splice(index, 1);
      };
      waiter.check = () => {
        if (this.text.includes(target)) {
          cleanup();
          resolve(this.text);
          return;
        }
        const error = this._waitFailure(target);
        if (error) {
          cleanup();
          reject(error);
        }
      };
      waiter.timer = setTimeout(() => {
        cleanup();
        reject(new Error(`PTY output timed out waiting for ${JSON.stringify(target)}`));
      }, timeoutMs);
      this.waiters.push(waiter);
    });
  }

  async send(data) {
    return this.client._request({
      type: 'pty.input',
      channel: this.channel,
      data: toBytes(data),
    }, 15000);
  }

  async line(text) {
    return this.send(`${text}\r`);
  }

  async resize(rows, cols) {
    const result = await this.client._request({ type: 'pty.resize', channel: this.channel, rows, cols }, 15000);
    this.rows = result.rows;
    this.cols = result.cols;
    return result;
  }

  async detach() {
    return this.client._request({ type: 'pty.detach', channel: this.channel }, 10000);
  }
}

export class GuestVmClient {
  constructor({
    workerUrl = new URL('./worker.js', import.meta.url),
    config,
    timeoutMs = 30000,
    onStatus = null,
    onCheckpoint = null,
    autoSaveOnVisibility = true,
  } = {}) {
    if (!config || typeof config !== 'object') throw new TypeError('config is required');
    this.config = { ...config, generation: config.generation ?? randomGeneration() };
    this.timeoutMs = timeoutMs;
    this.onStatus = onStatus;
    this.onCheckpoint = onCheckpoint;
    this.worker = new Worker(workerUrl, { type: 'module' });
    const channel = new MessageChannel();
    this.port = channel.port1;
    this.active = new Map();
    this.pending = new Map();
    this.ptys = new Map();
    this.checkpointEvents = [];
    this.nextControl = 0;
    this.visibilityHandler = null;
    if (autoSaveOnVisibility && this.config.checkpoint?.enabled !== false && globalThis.document?.addEventListener) {
      this.visibilityHandler = () => {
        if (globalThis.document.visibilityState === 'hidden') {
          this.saveCheckpoint({ automatic: true }).catch(() => {});
        }
      };
      globalThis.document.addEventListener('visibilitychange', this.visibilityHandler);
    }
    this.nextId = 0;
    this.status = 'starting';
    this.statusHistory = [];
    this.error = null;
    this.readyWaiters = [];
    this.readyInfo = null;
    this.hello = null;
    const handshake = new Promise((resolve, reject) => {
      this.hello = { resolve, reject, settled: false, timer: null };
    });
    this.handshake = handshake;
    this.hello.timer = setTimeout(() => {
      this._failHandshake(new Error('timed out waiting for VM worker hello'));
    }, 15000);
    this.port.onmessage = (event) => this._onMessage(event.data);
    if (typeof this.port.start === 'function') this.port.start();
    this.worker.onerror = (event) => {
      this._failHandshake(new Error(event.message || 'VM worker failed'));
      this._fail(new Error(event.message || 'VM worker failed'));
    };
    this.worker.onmessageerror = () => {
      this._failHandshake(new Error('VM worker message error'));
      this._fail(new Error('VM worker message error'));
    };
    this.worker.postMessage({ type: 'init', port: channel.port2, config: this.config }, [channel.port2]);
  }

  _failHandshake(error) {
    if (this.hello.settled) return;
    this.hello.settled = true;
    clearTimeout(this.hello.timer);
    this.hello.reject(error);
  }

  _send(message) {
    this.port.postMessage(message);
  }

  _onHello(message) {
    const capabilities = Array.isArray(message.capabilities) ? message.capabilities : [];
    if (message.version !== GUEST_PORT_PROXY.RPC_VERSION
        || message.protocolVersion !== GUEST_PORT_PROXY.PROTOCOL_VERSION
        || message.generation !== this.config.generation
        || !capabilities.includes('guest-port-proxy')) {
      const error = new Error('VM worker handshake mismatch');
      this._failHandshake(error);
      this._fail(error);
      return;
    }
    if (this.hello.settled) return;
    this.hello.settled = true;
    clearTimeout(this.hello.timer);
    this.hello.resolve(this);
  }

  _onStatus(message) {
    this.status = message.state;
    const entry = {
      state: message.state,
      guestBuildId: message.guestBuildId ?? null,
      message: message.message ?? null,
      generationId: message.generationId ?? null,
      recovered: message.recovered ?? null,
      checkpoint: message.checkpoint ?? null,
      initialCheckpoint: message.initialCheckpoint ?? null,
    };
    this.statusHistory.push(entry);
    if (this.onStatus) {
      try {
        this.onStatus(entry);
      } catch {
        // UI callbacks must not break the RPC transport.
      }
    }
    if (message.state === 'ready') {
      this.readyInfo = entry;
      for (const waiter of this.readyWaiters.splice(0)) {
        clearTimeout(waiter.timer);
        waiter.resolve(entry);
      }
    } else if (message.state === 'error') {
      const error = new Error(message.message || 'VM failed to start');
      this.error = error;
      for (const waiter of this.readyWaiters.splice(0)) {
        clearTimeout(waiter.timer);
        waiter.reject(error);
      }
      this._failActive(error);
    }
  }

  _failActive(error) {
    for (const [id, stream] of this.active) {
      stream._finish('error', error.message);
      this.active.delete(id);
    }
  }

  _fail(error) {
    this.error = error;
    this._failHandshake(error);
    for (const waiter of this.readyWaiters.splice(0)) {
      clearTimeout(waiter.timer);
      waiter.reject(error);
    }
    for (const [id, pending] of this.pending) {
      clearTimeout(pending.timer);
      pending.reject(error);
      this.pending.delete(id);
    }
    this._failActive(error);
  }

  _request(message, timeoutMs = 30000) {
    const id = `ctl-${++this.nextControl}`;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`timed out waiting for VM control response: ${message.type}`));
      }, timeoutMs);
      this.pending.set(id, { resolve, reject, timer });
      try {
        this._send({ ...message, id });
      } catch (error) {
        clearTimeout(timer);
        this.pending.delete(id);
        reject(error);
      }
    });
  }

  _onMessage(message) {
    if (!message || typeof message !== 'object' || typeof message.type !== 'string') return;
    if (message.type === 'hello') {
      this._onHello(message);
      return;
    }
    if (message.type === 'status') {
      this._onStatus(message);
      return;
    }
    if (message.type === 'control.result') {
      const pending = this.pending.get(message.id);
      if (!pending) return;
      clearTimeout(pending.timer);
      this.pending.delete(message.id);
      if (message.ok) {
        pending.resolve(message.value);
      } else {
        const error = new Error(message.error?.message || 'VM control request failed');
        error.code = message.error?.code || 'error';
        pending.reject(error);
      }
      return;
    }
    if (message.type === 'checkpoint') {
      this.checkpointEvents.push(message);
      if (this.checkpointEvents.length > 64) this.checkpointEvents.shift();
      if (this.onCheckpoint) {
        try { this.onCheckpoint(message); } catch {}
      }
      return;
    }
    if (message.type === 'pty.output') {
      const session = this.ptys.get(message.channel);
      if (session) {
        const data = message.data instanceof Uint8Array ? message.data : new Uint8Array(message.data);
        session._append(data);
      }
      return;
    }
    if (message.type === 'pty.exit') {
      this.ptys.get(message.channel)?._exit(message.code);
      return;
    }
    if (message.type === 'pty.error') {
      this.ptys.get(message.channel)?._error(message.message || 'PTY error');
      return;
    }
    if (!message.type.startsWith('response.')) return;
    const id = message.id;
    const stream = this.active.get(id);
    if (!stream) return;
    if (message.type === 'response.head') {
      if (!Number.isInteger(message.status) || message.status < 100 || message.status > 599
          || !message.headers || typeof message.headers !== 'object' || Array.isArray(message.headers)) {
        stream._finish('error', 'invalid guest response headers');
        this.active.delete(id);
        return;
      }
      stream._setHead(message.status, message.headers);
    } else if (message.type === 'response.chunk') {
      if (!(message.data instanceof Uint8Array) && !(message.data instanceof ArrayBuffer)) {
        stream._finish('error', 'invalid guest response chunk');
        this.active.delete(id);
        return;
      }
      stream._pushChunk(message.data);
    } else if (message.type === 'response.end') {
      stream._finish('end');
      this.active.delete(id);
    } else if (message.type === 'response.cancelled') {
      stream._finish('cancelled');
      this.active.delete(id);
    } else if (message.type === 'response.error') {
      stream._finish('error', message.message);
      this.active.delete(id);
    }
  }

  waitReady(timeoutMs = 120000) {
    if (this.error) return Promise.reject(this.error);
    if (this.status === 'ready') return Promise.resolve(this.readyInfo ?? { state: 'ready' });
    return new Promise((resolve, reject) => {
      const waiter = { resolve, reject, timer: null };
      waiter.timer = setTimeout(() => {
        const index = this.readyWaiters.indexOf(waiter);
        if (index >= 0) this.readyWaiters.splice(index, 1);
        reject(new Error('timed out waiting for guest ready'));
      }, timeoutMs);
      this.readyWaiters.push(waiter);
    });
  }

  async openStream(request, { timeoutMs = this.timeoutMs } = {}) {
    if (!request || typeof request !== 'object' || Array.isArray(request)) {
      throw new TypeError('request must be an object');
    }
    const id = `req-${++this.nextId}`;
    const stream = new ResponseStream(this, id);
    this.active.set(id, stream);
    this._send({ type: 'request.start', id, request });
    let timer = null;
    try {
      await Promise.race([
        stream.head,
        new Promise((_, reject) => {
          timer = setTimeout(() => reject(new Error('timed out waiting for guest response')), timeoutMs);
        }),
      ]);
      return stream;
    } catch (error) {
      stream._finish('error', error.message);
      this.active.delete(id);
      try {
        this._send({ type: 'request.cancel', id });
      } catch {}
      throw error;
    } finally {
      if (timer) clearTimeout(timer);
    }
  }

  async request(request, options) {
    const stream = await this.openStream(request, options);
    const body = await stream.collect();
    return { status: stream.status, headers: stream.headers, body };
  }

  async checkpointStatus() {
    return this._request({ type: 'checkpoint.status' }, 15000);
  }

  async saveCheckpoint({ automatic = false, timeoutMs = 120000 } = {}) {
    return this._request({ type: 'checkpoint.save', automatic }, timeoutMs);
  }

  async reset(timeoutMs = 60000) {
    try {
      return await this._request({ type: 'checkpoint.reset' }, timeoutMs);
    } finally {
      this.close();
    }
  }

  async exportWorkspace(timeoutMs = 30000) {
    const result = await this._request({ type: 'workspace.export' }, timeoutMs);
    const archive = result?.archive;
    if (archive instanceof Uint8Array) return archive;
    if (archive instanceof ArrayBuffer) return new Uint8Array(archive);
    throw new Error('invalid workspace export response');
  }

  async importWorkspace(archive, timeoutMs = 30000) {
    const bytes = toBytes(archive);
    return this._request({ type: 'workspace.import', archive: bytes }, timeoutMs);
  }

  async recoverWorkspace(timeoutMs = 30000) {
    return this._request({ type: 'checkpoint.recoverWorkspace' }, timeoutMs);
  }

  async attachPty(channel, timeoutMs = 15000) {
    if (channel !== 1 && channel !== 2) throw new Error('invalid PTY channel');
    const existing = this.ptys.get(channel);
    if (existing) return existing;
    const session = new ClientPty(this, channel);
    this.ptys.set(channel, session);
    try {
      const ready = await this._request({ type: 'pty.attach', channel }, timeoutMs);
      session.rows = ready.rows;
      session.cols = ready.cols;
      return session;
    } catch (error) {
      this.ptys.delete(channel);
      throw error;
    }
  }

  close() {
    if (this.visibilityHandler && globalThis.document?.removeEventListener) {
      globalThis.document.removeEventListener('visibilitychange', this.visibilityHandler);
      this.visibilityHandler = null;
    }
    try {
      this._send({ type: 'shutdown' });
    } catch {}
    try {
      this.port.close();
    } catch {}
    this.worker.terminate();
    const error = new Error('VM client closed');
    this._failHandshake(error);
    this._fail(error);
  }
}

export async function createGuestVmClient(options = {}) {
  const client = new GuestVmClient(options);
  await client.handshake;
  return client;
}
