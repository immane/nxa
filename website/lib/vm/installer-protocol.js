// Host side of the nxa WebVM private installer protocol (protocol v1).
// Binary framing matches packaging/webvm/installer/nxa-webvm-install.c.

export const PROTOCOL_VERSION = 1;
export const MAX_PACKAGE_BYTES = 16 * 1024 * 1024;
export const MAX_CHUNK_BYTES = 4000;

export const FRAME = Object.freeze({
  READY: 1, BEGIN: 2, DATA: 3, COMMIT: 4, ACK: 5, ERROR: 6, INSTALLED: 7,
});

export class InstallerError extends Error {}

const encoder = new TextEncoder();

function u16(value) { return [(value >>> 8) & 255, value & 255]; }
function u32(value) {
  return [(value >>> 24) & 255, (value >>> 16) & 255, (value >>> 8) & 255, value & 255];
}
function readU16(bytes, offset) { return (bytes[offset] << 8) | bytes[offset + 1]; }
function readU32(bytes, offset) {
  return ((bytes[offset] << 24) | (bytes[offset + 1] << 16) | (bytes[offset + 2] << 8) | bytes[offset + 3]) >>> 0;
}

export function encodeFrame(type, payload = new Uint8Array(), status = 0) {
  if (payload.byteLength > 65536) throw new InstallerError('payload too large');
  const frame = new Uint8Array(12 + payload.byteLength);
  frame.set([0x4e, 0x58, 0x49, 0x31], 0); // NXI1
  frame[4] = type;
  frame[5] = status;
  frame.set(u32(payload.byteLength), 8);
  frame.set(payload, 12);
  return frame;
}

export class Decoder {
  constructor() {
    this.buffer = new Uint8Array();
  }

  feed(chunk) {
    const merged = new Uint8Array(this.buffer.length + chunk.length);
    merged.set(this.buffer);
    merged.set(chunk, this.buffer.length);
    this.buffer = merged;
    const frames = [];
    while (this.buffer.length >= 12) {
      if (this.buffer[0] !== 0x4e || this.buffer[1] !== 0x58 || this.buffer[2] !== 0x49 || this.buffer[3] !== 0x31) {
        throw new InstallerError('invalid installer frame magic');
      }
      const type = this.buffer[4];
      const status = this.buffer[5];
      if (this.buffer[6] !== 0 || this.buffer[7] !== 0) throw new InstallerError('invalid installer frame flags');
      const length = readU32(this.buffer, 8);
      if (length > 65536) throw new InstallerError('installer frame too large');
      if (this.buffer.length < 12 + length) break;
      const payload = this.buffer.slice(12, 12 + length);
      this.buffer = this.buffer.slice(12 + length);
      frames.push({ type, status, payload });
    }
    return frames;
  }
}

function parseReady(payload) {
  if (payload.length < 10) throw new InstallerError('short ready frame');
  const version = readU16(payload, 0);
  const maxChunk = readU16(payload, 2);
  const maxPackage = readU32(payload, 4);
  const idLength = readU16(payload, 8);
  if (version !== PROTOCOL_VERSION) throw new InstallerError(`unsupported installer protocol ${version}`);
  if (payload.length !== 10 + idLength || idLength === 0) throw new InstallerError('malformed ready frame');
  const buildId = new TextDecoder().decode(payload.slice(10));
  return { version, maxChunk, maxPackage, buildId };
}

function parseError(status, payload) {
  const names = { 1: 'invalid', 2: 'too_large', 3: 'build_id', 4: 'digest', 5: 'io', 6: 'timeout', 7: 'protocol' };
  return new InstallerError(`${names[status] || `code_${status}`}: ${new TextDecoder().decode(payload)}`);
}

export function beginPayload(buildId, packageBytes, digest) {
  const id = encoder.encode(buildId);
  if (id.length === 0 || id.length > 63) throw new InstallerError('invalid build id');
  if (!(digest instanceof Uint8Array) || digest.length !== 32) throw new InstallerError('invalid digest');
  const payload = new Uint8Array(42 + id.length);
  payload.set(u16(PROTOCOL_VERSION), 0);
  payload.set(u16(0), 2);
  payload.set(u32(packageBytes), 4);
  payload.set(digest, 8);
  payload.set(u16(id.length), 40);
  payload.set(id, 42);
  return payload;
}

/**
 * @param {{ send: (bytes: Uint8Array) => Promise<void>, readFrame: (timeoutMs: number) => Promise<{type:number,status:number,payload:Uint8Array}>, packageBytes: Uint8Array, buildId: string, digest: Uint8Array, timeoutMs?: number }} input
 */
export async function installOverChannel({ send, readFrame, packageBytes, buildId, digest, timeoutMs = 60000 }) {
  const deadline = Date.now() + timeoutMs;
  const remaining = () => Math.max(1, deadline - Date.now());
  let frame = await readFrame(remaining());
  if (frame.type !== FRAME.READY || frame.status !== 0) throw new InstallerError(`expected ready, got ${frame.type}/${frame.status}`);
  const ready = parseReady(frame.payload);
  if (ready.buildId !== buildId) throw new InstallerError(`guest build id mismatch: ${ready.buildId} != ${buildId}`);
  if (ready.maxChunk <= 0 || ready.maxChunk > MAX_CHUNK_BYTES) throw new InstallerError('invalid guest chunk size');
  if (packageBytes.length === 0 || packageBytes.length > Math.min(ready.maxPackage, MAX_PACKAGE_BYTES)) {
    throw new InstallerError('package exceeds the guest limit');
  }
  await send(encodeFrame(FRAME.BEGIN, beginPayload(buildId, packageBytes.length, digest)));
  frame = await readFrame(remaining());
  if (frame.type === FRAME.ERROR) throw parseError(frame.status, frame.payload);
  if (frame.type !== FRAME.ACK || frame.status !== 0 || frame.payload.length !== 4 || readU32(frame.payload, 0) !== 0) {
    throw new InstallerError('expected initial ack');
  }
  let sent = 0;
  while (sent < packageBytes.length) {
    const chunk = packageBytes.slice(sent, sent + ready.maxChunk);
    await send(encodeFrame(FRAME.DATA, chunk));
    sent += chunk.length;
    frame = await readFrame(remaining());
    if (frame.type === FRAME.ERROR) throw parseError(frame.status, frame.payload);
    if (frame.type !== FRAME.ACK || frame.status !== 0 || frame.payload.length !== 4 || readU32(frame.payload, 0) !== sent) {
      throw new InstallerError(`unexpected ack after ${sent} bytes`);
    }
  }
  await send(encodeFrame(FRAME.COMMIT));
  frame = await readFrame(remaining());
  if (frame.type === FRAME.ERROR) throw parseError(frame.status, frame.payload);
  if (frame.type !== FRAME.INSTALLED || frame.status !== 0 || frame.payload.length !== 36) {
    throw new InstallerError(`unexpected final frame ${frame.type}`);
  }
  const bytes = readU32(frame.payload, 0);
  const actual = frame.payload.slice(4);
  for (let i = 0; i < 32; i += 1) {
    if (actual[i] !== digest[i]) throw new InstallerError('installed digest mismatch');
  }
  if (bytes !== packageBytes.length) throw new InstallerError('installed size mismatch');
  const digestHex = Array.from(actual, (byte) => byte.toString(16).padStart(2, '0')).join('');
  return { bytes, digestHex, ready };
}

export { Decoder as FrameDecoder };
export { u32 as encodeU32, u16 as encodeU16 };
