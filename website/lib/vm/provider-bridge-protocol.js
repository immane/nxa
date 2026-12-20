// NXB1 framing shared by the guest bridge agent, host Worker and Rust client.
export const BRIDGE_MAGIC = Uint8Array.of(0x4e, 0x58, 0x42, 0x31); // NXB1

export const BRIDGE = Object.freeze({
  OPEN: 1,
  META: 2,
  BODY: 3,
  END: 4,
  CANCEL: 5,
  HEAD: 0x81,
  HEAD_META: 0x82,
  DATA: 0x83,
  CLOSE: 0x84,
  ERROR: 0x85,
});

export const BRIDGE_LIMITS = Object.freeze({
  HEADER_BYTES: 12,
  MAX_PAYLOAD: 4000,
  MAX_META_BYTES: 16 * 1024,
  MAX_BODY_BYTES: 8 * 1024 * 1024,
  MAX_STREAMS: 8,
});

export function encodeBridgeFrame(type, { stream = 0, status = 0, payload = new Uint8Array() } = {}) {
  const bytes = payload instanceof Uint8Array ? payload : new Uint8Array(payload);
  if (bytes.length > BRIDGE_LIMITS.MAX_PAYLOAD) throw new RangeError('provider bridge frame too large');
  const frame = new Uint8Array(BRIDGE_LIMITS.HEADER_BYTES + bytes.length);
  frame.set(BRIDGE_MAGIC, 0);
  frame[4] = type;
  frame[5] = status;
  const view = new DataView(frame.buffer, frame.byteOffset, BRIDGE_LIMITS.HEADER_BYTES);
  view.setUint16(6, stream & 0xffff, false);
  view.setUint32(8, bytes.length, false);
  frame.set(bytes, BRIDGE_LIMITS.HEADER_BYTES);
  return frame;
}

export class BridgeFrameDecoder {
  constructor() {
    this.buffer = new Uint8Array(0);
  }

  feed(chunk) {
    const incoming = chunk instanceof Uint8Array ? chunk : new Uint8Array(chunk);
    if (incoming.length === 0) return [];
    const joined = new Uint8Array(this.buffer.length + incoming.length);
    joined.set(this.buffer, 0);
    joined.set(incoming, this.buffer.length);
    const frames = [];
    let offset = 0;
    while (joined.length - offset >= BRIDGE_LIMITS.HEADER_BYTES) {
      const magic = joined.subarray(offset, offset + 4);
      if (magic[0] !== BRIDGE_MAGIC[0] || magic[1] !== BRIDGE_MAGIC[1]
          || magic[2] !== BRIDGE_MAGIC[2] || magic[3] !== BRIDGE_MAGIC[3]) {
        throw new Error('invalid provider bridge frame magic');
      }
      const view = new DataView(joined.buffer, joined.byteOffset + offset, BRIDGE_LIMITS.HEADER_BYTES);
      const type = joined[offset + 4];
      const status = joined[offset + 5];
      const stream = view.getUint16(6, false);
      const length = view.getUint32(8, false);
      if (length > BRIDGE_LIMITS.MAX_PAYLOAD) throw new Error('provider bridge frame too large');
      if (joined.length - offset < BRIDGE_LIMITS.HEADER_BYTES + length) break;
      frames.push({
        type,
        status,
        stream,
        payload: joined.slice(offset + BRIDGE_LIMITS.HEADER_BYTES, offset + BRIDGE_LIMITS.HEADER_BYTES + length),
      });
      offset += BRIDGE_LIMITS.HEADER_BYTES + length;
    }
    this.buffer = joined.slice(offset);
    return frames;
  }
}
