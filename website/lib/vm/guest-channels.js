// Browser/Node channel client for the P2 guest PTY and Web proxy protocols.
// Pure ESM with no platform imports; a transport supplies async frame sending
// and feeds raw bytes received from the guest virtio-console port.

export const HEADER_BYTES = 12;
export const MAX_PAYLOAD = 4000;
export const PTY_MAGIC = Uint8Array.of(0x4e, 0x58, 0x50, 0x31); // NXP1
export const WEB_MAGIC = Uint8Array.of(0x4e, 0x58, 0x57, 0x31); // NXW1

export const PTY = Object.freeze({
  ATTACH: 1,
  INPUT: 2,
  RESIZE: 3,
  DETACH: 4,
  RESTART: 5,
  READY: 0x81,
  OUTPUT: 0x82,
  EXIT: 0x83,
  ERROR: 0x84,
});

export const WEB = Object.freeze({
  OPEN: 1,
  REQUEST: 2,
  END: 3,
  CANCEL: 4,
  WORKSPACE_EXPORT: 5,
  WORKSPACE_IMPORT: 6,
  WORKSPACE_DATA: 7,
  WORKSPACE_END: 8,
  RESPONSE: 0x81,
  CLOSE: 0x82,
  ERROR: 0x83,
});

export const MAX_WORKSPACE_BYTES = 16 * 1024 * 1024;

const encoder = new TextEncoder();
const decoder = new TextDecoder();

export class ChannelTimeoutError extends Error {
  constructor(message) {
    super(message);
    this.name = 'ChannelTimeoutError';
  }
}

export function toBytes(value) {
  if (value instanceof Uint8Array) return value;
  if (typeof value === 'string') return encoder.encode(value);
  if (value instanceof ArrayBuffer) return new Uint8Array(value);
  if (ArrayBuffer.isView(value)) return new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
  if (Array.isArray(value)) return Uint8Array.from(value);
  throw new TypeError('expected bytes, string, ArrayBufferView or ArrayBuffer');
}

export function decodeText(value) {
  return decoder.decode(toBytes(value));
}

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

function appendCapped(current, chunk, cap) {
  if (chunk.length >= cap) return chunk.slice(chunk.length - cap);
  const keep = Math.min(current.length, cap - chunk.length);
  const output = new Uint8Array(keep + chunk.length);
  if (keep > 0) output.set(current.subarray(current.length - keep), 0);
  output.set(chunk, keep);
  return output;
}

export function findBytes(haystack, needle) {
  if (needle.length === 0) return 0;
  if (needle.length > haystack.length) return -1;
  const first = needle[0];
  const last = haystack.length - needle.length;
  outer: for (let index = 0; index <= last; index += 1) {
    if (haystack[index] !== first) continue;
    for (let offset = 1; offset < needle.length; offset += 1) {
      if (haystack[index + offset] !== needle[offset]) continue outer;
    }
    return index;
  }
  return -1;
}

export function encodeFrame(magic, type, { stream = 0, status = 0, payload = new Uint8Array() } = {}) {
  const bytes = toBytes(payload);
  if (bytes.length > MAX_PAYLOAD) throw new RangeError('channel frame payload exceeds 4000 bytes');
  const output = new Uint8Array(HEADER_BYTES + bytes.length);
  output.set(magic, 0);
  output[4] = type;
  output[5] = status;
  const view = new DataView(output.buffer, output.byteOffset, HEADER_BYTES);
  view.setUint16(6, stream & 0xffff, false);
  view.setUint32(8, bytes.length, false);
  output.set(bytes, HEADER_BYTES);
  return output;
}

export class FrameDecoder {
  constructor() {
    this.buffer = new Uint8Array(0);
  }

  feed(chunk) {
    const incoming = toBytes(chunk);
    if (incoming.length === 0) return [];
    const joined = new Uint8Array(this.buffer.length + incoming.length);
    joined.set(this.buffer, 0);
    joined.set(incoming, this.buffer.length);
    const frames = [];
    let offset = 0;
    while (joined.length - offset >= HEADER_BYTES) {
      const magic = joined.subarray(offset, offset + 4);
      const valid = magic[0] === 0x4e && magic[1] === 0x58 && (magic[2] === 0x50 || magic[2] === 0x57) && magic[3] === 0x31;
      if (!valid) throw new Error('invalid channel frame magic');
      const view = new DataView(joined.buffer, joined.byteOffset + offset, HEADER_BYTES);
      const type = joined[offset + 4];
      const status = joined[offset + 5];
      const stream = view.getUint16(6, false);
      const length = view.getUint32(8, false);
      if (length > MAX_PAYLOAD) throw new Error('oversized channel frame');
      if (joined.length - offset < HEADER_BYTES + length) break;
      frames.push({
        magic: magic.slice(),
        type,
        status,
        stream,
        payload: joined.slice(offset + HEADER_BYTES, offset + HEADER_BYTES + length),
      });
      offset += HEADER_BYTES + length;
    }
    this.buffer = joined.slice(offset);
    return frames;
  }
}

class SerializedChannel {
  constructor(rawSend, onFrame, timeoutMs) {
    this.rawSend = rawSend;
    this.onFrame = onFrame;
    this.timeoutMs = timeoutMs;
    this.decoder = new FrameDecoder();
    this.chain = Promise.resolve();
    this.failed = null;
    this.waiters = [];
  }

  feed(chunk) {
    if (this.failed) return;
    let frames;
    try {
      frames = this.decoder.feed(chunk);
    } catch (error) {
      this.fail(error);
      return;
    }
    try {
      for (const frame of frames) this.onFrame(frame);
    } catch (error) {
      this.fail(error);
      return;
    }
    if (frames.length > 0) this.wake();
  }

  fail(error) {
    if (this.failed) return;
    this.failed = error instanceof Error ? error : new Error(String(error));
    this.wake();
  }

  wake() {
    for (const waiter of [...this.waiters]) waiter.check();
  }

  send(magic, type, options) {
    const frame = encodeFrame(magic, type, options);
    const next = this.chain.then(() => this.rawSend(frame));
    this.chain = next.catch(() => {});
    return next;
  }

  waitUntil(check, timeoutMs, description) {
    if (this.failed) return Promise.reject(this.failed);
    let initial;
    try {
      initial = check();
    } catch (error) {
      return Promise.reject(error);
    }
    if (initial !== undefined) return Promise.resolve(initial);
    return new Promise((resolve, reject) => {
      const waiter = {};
      const cleanup = () => {
        clearTimeout(waiter.timer);
        const index = this.waiters.indexOf(waiter);
        if (index >= 0) this.waiters.splice(index, 1);
      };
      waiter.check = () => {
        if (this.failed) {
          cleanup();
          reject(this.failed);
          return;
        }
        let value;
        try {
          value = check();
        } catch (error) {
          cleanup();
          reject(error);
          return;
        }
        if (value !== undefined) {
          cleanup();
          resolve(value);
        }
      };
      waiter.timer = setTimeout(() => {
        cleanup();
        reject(new ChannelTimeoutError(`timed out waiting for ${description}`));
      }, timeoutMs ?? this.timeoutMs);
      this.waiters.push(waiter);
    });
  }
}

export class WebChannel {
  constructor(rawSend, { timeoutMs = 10000 } = {}) {
    this.timeoutMs = timeoutMs;
    this.nextStream = 1;
    this.streams = new Map();
    this.channel = new SerializedChannel(rawSend, (frame) => this.onFrame(frame), timeoutMs);
  }

  feed(chunk) {
    this.channel.feed(chunk);
  }

  onFrame(frame) {
    if (frame.magic[0] !== WEB_MAGIC[0] || frame.magic[2] !== WEB_MAGIC[2]) {
      throw new Error('unexpected frame magic in Web channel');
    }
    const state = this.streams.get(frame.stream);
    if (!state) return;
    if (frame.type === WEB.RESPONSE) {
      state.chunks.push(frame.payload);
    } else if (frame.type === WEB.CLOSE) {
      state.closed = true;
      state.closeStatus = frame.status;
    } else if (frame.type === WEB.ERROR) {
      state.error = decodeText(frame.payload);
      state.closed = true;
      state.closeStatus = 1;
    }
  }

  async rawRequest(method, path, body = new Uint8Array(), headers = {}) {
    const bodyBytes = toBytes(body);
    let head = `${method} ${path} HTTP/1.1\r\n`;
    for (const [name, value] of Object.entries(headers ?? {})) head += `${name}: ${value}\r\n`;
    if (bodyBytes.length > 0) head += `Content-Length: ${bodyBytes.length}\r\n`;
    head += '\r\n';
    return concatBytes([encoder.encode(head), bodyBytes]);
  }

  async openRequest(rawRequestBytes, { port = null } = {}) {
    let openPayload = new Uint8Array(0);
    if (port !== null && port !== undefined) {
      if (!Number.isInteger(port) || port < 1 || port > 65535) {
        throw new RangeError('guest port must be an integer between 1 and 65535');
      }
      openPayload = new Uint8Array(2);
      openPayload[0] = (port >> 8) & 0xff;
      openPayload[1] = port & 0xff;
    }
    const id = this.nextStream;
    this.nextStream = (this.nextStream + 1) & 0xffff || 1;
    this.streams.set(id, { chunks: [], closed: false, closeStatus: 0, error: null, port: port ?? null });
    const request = toBytes(rawRequestBytes);
    await this.channel.send(WEB_MAGIC, WEB.OPEN, { stream: id, payload: openPayload });
    for (let offset = 0; offset < request.length; offset += MAX_PAYLOAD) {
      await this.channel.send(WEB_MAGIC, WEB.REQUEST, {
        stream: id,
        payload: request.subarray(offset, offset + MAX_PAYLOAD),
      });
    }
    await this.channel.send(WEB_MAGIC, WEB.END, { stream: id });
    return id;
  }

  async openStream(method, path, body = new Uint8Array(), headers = {}, { port = null } = {}) {
    const raw = await this.rawRequest(method, path, body, headers);
    const id = await this.openRequest(raw, { port });
    return new HttpStream(this, id);
  }

  async request(method, path, body = new Uint8Array(), headers = {}, timeoutMs = 15000, { port = null } = {}) {
    const stream = await this.openStream(method, path, body, headers, { port });
    await stream.status(timeoutMs);
    const responseBody = await stream.readAll(timeoutMs);
    return { status: stream.statusCode, headers: stream.headers, body: responseBody };
  }

  async requestPort(port, method, path, body = new Uint8Array(), headers = {}, timeoutMs = 15000) {
    return this.request(method, path, body, headers, timeoutMs, { port });
  }

  async readRawChunk(stream, timeoutMs) {
    const state = this.streams.get(stream);
    if (!state) throw new Error('unknown Web stream');
    await this.channel.waitUntil(
      () => (state.chunks.length > 0 || state.closed || state.error ? true : undefined),
      timeoutMs ?? this.timeoutMs,
      'Web stream data',
    );
    if (state.chunks.length > 0) return state.chunks.shift();
    if (state.error) throw new Error(`Web channel error: ${state.error}`);
    return null;
  }

  cancel(stream) {
    return this.channel.send(WEB_MAGIC, WEB.CANCEL, { stream });
  }

  async _collectWorkspace(stream, timeoutMs) {
    const chunks = [];
    let total = 0;
    const deadline = Date.now() + timeoutMs;
    for (;;) {
      const state = this.streams.get(stream);
      if (!state) throw new Error('unknown workspace stream');
      if (state.error) {
        this.streams.delete(stream);
        throw new Error(`Web channel error: ${state.error}`);
      }
      if (state.chunks.length > 0) {
        const chunk = state.chunks.shift();
        total += chunk.length;
        if (total > MAX_WORKSPACE_BYTES) {
          await this.cancel(stream).catch(() => {});
          this.streams.delete(stream);
          throw new Error('workspace archive is too large');
        }
        chunks.push(chunk);
        continue;
      }
      if (state.closed) {
        const status = state.closeStatus;
        this.streams.delete(stream);
        if (status !== 0) throw new Error('workspace export was cancelled');
        return concatBytes(chunks);
      }
      const remaining = deadline - Date.now();
      if (remaining <= 0) {
        await this.cancel(stream).catch(() => {});
        this.streams.delete(stream);
        throw new ChannelTimeoutError('timed out waiting for workspace export');
      }
      await this.channel.waitUntil(
        () => (state.chunks.length > 0 || state.closed || state.error ? true : undefined),
        remaining,
        'workspace export',
      );
    }
  }

  async exportWorkspace({ timeoutMs = this.timeoutMs } = {}) {
    const id = this.nextStream;
    this.nextStream = (this.nextStream + 1) & 0xffff || 1;
    this.streams.set(id, { chunks: [], closed: false, closeStatus: 0, error: null, port: null });
    await this.channel.send(WEB_MAGIC, WEB.WORKSPACE_EXPORT, { stream: id });
    return this._collectWorkspace(id, timeoutMs);
  }

  async importWorkspace(archive, { timeoutMs = this.timeoutMs } = {}) {
    const bytes = toBytes(archive);
    if (bytes.length > MAX_WORKSPACE_BYTES) throw new Error('workspace archive is too large');
    const id = this.nextStream;
    this.nextStream = (this.nextStream + 1) & 0xffff || 1;
    this.streams.set(id, { chunks: [], closed: false, closeStatus: 0, error: null, port: null });
    try {
      await this.channel.send(WEB_MAGIC, WEB.WORKSPACE_IMPORT, { stream: id });
      for (let offset = 0; offset < bytes.length; offset += MAX_PAYLOAD) {
        await this.channel.send(WEB_MAGIC, WEB.WORKSPACE_DATA, {
          stream: id,
          payload: bytes.subarray(offset, offset + MAX_PAYLOAD),
        });
      }
      await this.channel.send(WEB_MAGIC, WEB.WORKSPACE_END, { stream: id });
      const state = this.streams.get(id);
      const deadline = Date.now() + timeoutMs;
      await this.channel.waitUntil(
        () => (state.closed || state.error ? true : undefined),
        timeoutMs,
        'workspace import',
      );
      if (Date.now() > deadline) throw new ChannelTimeoutError('timed out waiting for workspace import');
      if (state.error) throw new Error(`Web channel error: ${state.error}`);
      if (state.closeStatus !== 0) throw new Error('workspace import was cancelled');
      return { bytes: bytes.length };
    } finally {
      this.streams.delete(id);
    }
  }
}

export class HttpStream {
  constructor(web, stream) {
    this.web = web;
    this.stream = stream;
    this.headerBytes = new Uint8Array(0);
    this.headersDone = false;
    this.headers = {};
    this.statusCode = 0;
    this.pending = [];
    this.sseBuffer = new Uint8Array(0);
    this.closed = false;
  }

  parseHeaders() {
    const text = decodeText(this.headerBytes);
    const lines = text.split('\r\n');
    const statusLine = lines[0]?.split(/\s+/) ?? [];
    this.statusCode = statusLine.length > 1 && /^\d+$/.test(statusLine[1]) ? Number(statusLine[1]) : 0;
    for (const line of lines.slice(1)) {
      const colon = line.indexOf(':');
      if (colon < 0) continue;
      this.headers[line.slice(0, colon).trim().toLowerCase()] = line.slice(colon + 1).trim();
    }
  }

  async pull(timeoutMs) {
    const deadline = timeoutMs === undefined ? undefined : Date.now() + timeoutMs;
    const chunk = await this.web.readRawChunk(
      this.stream,
      deadline === undefined ? undefined : Math.max(1, deadline - Date.now()),
    );
    if (!chunk) return null;
    if (!this.headersDone) {
      const joined = concatBytes([this.headerBytes, chunk]);
      const marker = findBytes(joined, Uint8Array.of(13, 10, 13, 10));
      if (marker < 0) {
        this.headerBytes = joined;
        return this.pull(deadline === undefined ? undefined : Math.max(1, deadline - Date.now()));
      }
      this.headerBytes = joined.slice(0, marker + 4);
      this.headersDone = true;
      this.parseHeaders();
      const leftover = joined.slice(marker + 4);
      if (leftover.length > 0) this.pending.push(leftover);
      return new Uint8Array(0);
    }
    return chunk;
  }

  async status(timeoutMs = 10000) {
    const deadline = Date.now() + timeoutMs;
    while (!this.headersDone) {
      const remaining = deadline - Date.now();
      if (remaining <= 0) throw new ChannelTimeoutError('timed out waiting for HTTP headers');
      let chunk;
      try {
        chunk = await this.pull(remaining);
      } catch (error) {
        if (error instanceof ChannelTimeoutError) throw new Error('timed out waiting for HTTP headers');
        throw error;
      }
      if (chunk === null) throw new Error('Web stream closed before HTTP headers');
    }
    return this.statusCode;
  }

  async readBodyChunk(timeoutMs) {
    if (this.pending.length > 0) return this.pending.shift();
    if (!this.headersDone) {
      await this.status(timeoutMs);
      if (this.pending.length > 0) return this.pending.shift();
    }
    if (this.closed) return null;
    const deadline = timeoutMs === undefined ? undefined : Date.now() + timeoutMs;
    for (;;) {
      const remaining = deadline === undefined ? undefined : Math.max(1, deadline - Date.now());
      if (deadline !== undefined && Date.now() >= deadline) {
        throw new ChannelTimeoutError('timed out waiting for HTTP body');
      }
      const chunk = await this.web.readRawChunk(this.stream, remaining);
      if (chunk === null) {
        this.closed = true;
        return null;
      }
      if (chunk.length > 0) return chunk;
    }
  }

  async readAll(timeoutMs = 15000) {
    const deadline = Date.now() + timeoutMs;
    const chunks = [];
    for (;;) {
      const remaining = deadline - Date.now();
      if (remaining <= 0) throw new ChannelTimeoutError('timed out reading HTTP body');
      const chunk = await this.readBodyChunk(remaining);
      if (chunk === null) return concatBytes(chunks);
      chunks.push(chunk);
    }
  }

  async readSseEvent(timeoutMs = 15000) {
    const deadline = Date.now() + timeoutMs;
    for (;;) {
      const marker = findBytes(this.sseBuffer, Uint8Array.of(10, 10));
      if (marker >= 0) {
        const frame = this.sseBuffer.slice(0, marker);
        this.sseBuffer = this.sseBuffer.slice(marker + 2);
        const text = decodeText(frame);
        for (const line of text.split('\n')) {
          if (!line.startsWith('data: ')) continue;
          const payload = line.slice(6).replace(/\r$/, '');
          if (payload === '[DONE]') return null;
          return JSON.parse(payload);
        }
        continue;
      }
      const remaining = deadline - Date.now();
      if (remaining <= 0) throw new ChannelTimeoutError('timed out waiting for SSE event');
      let chunk;
      try {
        chunk = await this.readBodyChunk(remaining);
      } catch (error) {
        if (error instanceof ChannelTimeoutError) {
          throw new ChannelTimeoutError('timed out waiting for SSE event');
        }
        throw error;
      }
      if (chunk === null) return null;
      this.sseBuffer = concatBytes([this.sseBuffer, chunk]);
    }
  }

  cancel() {
    return this.web.cancel(this.stream);
  }
}

export class PtyChannel {
  constructor(rawSend, { timeoutMs = 10000 } = {}) {
    this.timeoutMs = timeoutMs;
    this.rows = 24;
    this.cols = 80;
    this.attached = false;
    this.exitCode = null;
    this.readyQueue = [];
    this.errorQueue = [];
    this.availableChunks = [];
    this.availableLength = 0;
    this.buffer = new Uint8Array(0);
    this.outputVersion = 0;
    this.onOutput = null;
    this.onExit = null;
    this.onError = null;
    this.channel = new SerializedChannel(rawSend, (frame) => this.onFrame(frame), timeoutMs);
  }

  feed(chunk) {
    this.channel.feed(chunk);
  }

  onFrame(frame) {
    if (frame.magic[0] !== PTY_MAGIC[0] || frame.magic[2] !== PTY_MAGIC[2]) {
      throw new Error('unexpected frame magic in PTY channel');
    }
    if (frame.type === PTY.OUTPUT) {
      const payload = frame.payload;
      this.availableChunks.push(payload);
      this.availableLength += payload.length;
      this.buffer = appendCapped(this.buffer, payload, 1024 * 1024);
      this.outputVersion += 1;
      if (this.onOutput) this.onOutput(payload);
    } else if (frame.type === PTY.READY) {
      if (frame.payload.length !== 4) throw new Error('malformed PTY ready frame');
      const view = new DataView(frame.payload.buffer, frame.payload.byteOffset, 4);
      const ready = { rows: view.getUint16(0, false), cols: view.getUint16(2, false) };
      this.readyQueue.push(ready);
    } else if (frame.type === PTY.EXIT) {
      if (frame.payload.length === 4) {
        const view = new DataView(frame.payload.buffer, frame.payload.byteOffset, 4);
        this.exitCode = view.getUint32(0, false);
      } else {
        this.exitCode = -1;
      }
      if (this.onExit) this.onExit(this.exitCode);
    } else if (frame.type === PTY.ERROR) {
      const message = decodeText(frame.payload);
      this.errorQueue.push(message);
      if (this.onError) this.onError(message);
    }
  }

  async waitReady(timeoutMs = this.timeoutMs) {
    const result = await this.channel.waitUntil(() => {
      if (this.errorQueue.length > 0) return { error: this.errorQueue.shift() };
      if (this.readyQueue.length > 0) return { ready: this.readyQueue.shift() };
      return undefined;
    }, timeoutMs, 'PTY ready');
    if (result.error) throw new Error(`PTY error: ${result.error}`);
    this.rows = result.ready.rows;
    this.cols = result.ready.cols;
    return result.ready;
  }

  async attach(timeoutMs = this.timeoutMs) {
    this.errorQueue.length = 0;
    await this.channel.send(PTY_MAGIC, PTY.ATTACH);
    this.attached = true;
    return this.waitReady(timeoutMs);
  }

  async detach() {
    this.attached = false;
    await this.channel.send(PTY_MAGIC, PTY.DETACH);
  }

  async resize(rows, cols) {
    this.rows = rows;
    this.cols = cols;
    const payload = new Uint8Array(4);
    const view = new DataView(payload.buffer);
    view.setUint16(0, rows, false);
    view.setUint16(2, cols, false);
    await this.channel.send(PTY_MAGIC, PTY.RESIZE, { payload });
  }

  async send(data) {
    const bytes = toBytes(data);
    for (let offset = 0; offset < bytes.length; offset += MAX_PAYLOAD) {
      await this.channel.send(PTY_MAGIC, PTY.INPUT, {
        payload: bytes.subarray(offset, offset + MAX_PAYLOAD),
      });
    }
  }

  async line(text) {
    await this.send(`${text}\r`);
  }

  async restart(timeoutMs = this.timeoutMs) {
    this.exitCode = null;
    this.readyQueue.length = 0;
    this.errorQueue.length = 0;
    await this.channel.send(PTY_MAGIC, PTY.RESTART);
    return this.waitReady(timeoutMs);
  }

  takeAvailable() {
    const chunks = this.availableChunks;
    this.availableChunks = [];
    this.availableLength = 0;
    return concatBytes(chunks);
  }

  clearOutputHistory() {
    this.buffer = new Uint8Array(0);
  }

  async readAvailable(timeoutMs = 200) {
    if (this.availableLength > 0) return this.takeAvailable();
    try {
      await this.channel.waitUntil(
        () => (this.availableLength > 0 || this.exitCode !== null ? true : undefined),
        timeoutMs,
        'PTY output',
      );
    } catch (error) {
      if (error instanceof ChannelTimeoutError) return new Uint8Array(0);
      throw error;
    }
    return this.takeAvailable();
  }

  async waitFor(needle, timeoutMs = this.timeoutMs) {
    const target = toBytes(needle);
    const deadline = Date.now() + timeoutMs;
    let seenVersion = -1;
    for (;;) {
      if (findBytes(this.buffer, target) >= 0) return this.buffer.slice();
      if (this.exitCode !== null) {
        throw new Error(`PTY exited (${this.exitCode}) before ${JSON.stringify(decodeText(target))}`);
      }
      if (this.outputVersion === seenVersion) {
        const remaining = deadline - Date.now();
        if (remaining <= 0) {
          const tail = decodeText(this.buffer.slice(Math.max(0, this.buffer.length - 1200)));
          throw new Error(`PTY output missing ${JSON.stringify(decodeText(target))}: ${tail}`);
        }
        try {
          await this.channel.waitUntil(
            () => (this.outputVersion !== seenVersion || this.exitCode !== null ? true : undefined),
            remaining,
            'PTY output',
          );
        } catch (error) {
          if (error instanceof ChannelTimeoutError) continue;
          throw error;
        }
      }
      seenVersion = this.outputVersion;
    }
  }

  async waitExit(timeoutMs = this.timeoutMs) {
    await this.channel.waitUntil(
      () => (this.exitCode !== null ? this.exitCode : undefined),
      timeoutMs,
      'PTY exit',
    );
    return this.exitCode;
  }
}
