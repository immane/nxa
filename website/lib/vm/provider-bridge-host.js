// Host side of the NXB1 Provider Bridge. The guest agent relays structured
// provider requests from nxa's Rust transport; this module forwards them
// through the browser Direct/Offline bridge and streams raw HTTP response
// frames back. All request encoding, SSE parsing and retry policy stay in Rust.

import { createDirectBridge } from '../bridge/direct.js';
import { createOfflineBridge } from '../bridge/offline.js';
import { BridgeError, validateRequest } from '../bridge/protocol.js';
import { toBytes } from './guest-channels.js';
import {
  BRIDGE,
  BRIDGE_LIMITS,
  BridgeFrameDecoder,
  encodeBridgeFrame,
} from './provider-bridge-protocol.js';

const encoder = new TextEncoder();
const decoder = new TextDecoder();

function errorCode(error) {
  if (error instanceof BridgeError) return error.code;
  if (typeof error?.code === 'string') return error.code;
  return 'network';
}

function sanitizeMessage(error) {
  const raw = error instanceof Error ? error.message : String(error ?? 'provider request failed');
  const cleaned = raw.replace(/[\r\n\0]+/g, ' ').trim();
  return (cleaned || 'provider request failed').slice(0, 240);
}

function concatChunks(chunks, total) {
  const output = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    output.set(chunk, offset);
    offset += chunk.length;
  }
  return output;
}

function validateMetadata(metadata) {
  if (!metadata || typeof metadata !== 'object' || Array.isArray(metadata)) {
    throw new BridgeError('invalid', 'provider request metadata is invalid');
  }
  if (typeof metadata.method !== 'string' || typeof metadata.url !== 'string') {
    throw new BridgeError('invalid', 'provider request metadata is invalid');
  }
  if (!metadata.headers || typeof metadata.headers !== 'object' || Array.isArray(metadata.headers)) {
    throw new BridgeError('invalid', 'provider request headers are invalid');
  }
  const entries = Object.entries(metadata.headers);
  if (entries.length > 64) throw new BridgeError('invalid', 'too many provider headers');
  const headers = {};
  for (const [name, value] of entries) {
    if (typeof value !== 'string') throw new BridgeError('invalid', 'provider header value is invalid');
    headers[name] = value;
  }
  return { method: metadata.method, url: metadata.url, headers };
}

export function createProviderBridgeHost({ mode = 'offline', allowedOrigins = [], generation, sendFrame }) {
  if (typeof sendFrame !== 'function') throw new TypeError('sendFrame is required');
  if (typeof generation !== 'string' || generation.length === 0) throw new TypeError('generation is required');
  const bridgeGeneration = `${generation}:provider`.slice(0, 128);
  let bridge;
  if (mode === 'direct') {
    bridge = createDirectBridge({ allowedOrigins, generation: bridgeGeneration });
  } else if (mode === 'offline' || mode === undefined || mode === null) {
    bridge = createOfflineBridge({ generation: bridgeGeneration });
  } else {
    throw new Error(`unsupported provider bridge mode: ${String(mode)}`);
  }
  const decoderInstance = new BridgeFrameDecoder();
  const active = new Map();
  let sendChain = Promise.resolve();
  let closed = false;

  function enqueue(frame) {
    const next = sendChain.then(() => sendFrame(frame));
    sendChain = next.catch(() => {});
    return next;
  }

  function post(type, stream, payload = new Uint8Array()) {
    if (closed) return Promise.resolve();
    return enqueue(encodeBridgeFrame(type, { stream, payload }));
  }

  function sendError(stream, code, message) {
    const payload = encoder.encode(JSON.stringify({ code, message: sanitizeMessage(message) }));
    return post(BRIDGE.ERROR, stream, payload).catch(() => {});
  }

  async function sendHead(stream, status, headers) {
    const metadata = encoder.encode(JSON.stringify({
      status,
      headers: [...headers.entries()].map(([name, value]) => [name, value]),
    }));
    const first = metadata.length <= BRIDGE_LIMITS.MAX_PAYLOAD - 4
      ? metadata.length
      : BRIDGE_LIMITS.MAX_PAYLOAD - 4;
    const open = new Uint8Array(4 + first);
    new DataView(open.buffer).setUint32(0, metadata.length, false);
    open.set(metadata.subarray(0, first), 4);
    await post(BRIDGE.HEAD, stream, open);
    let offset = first;
    while (offset < metadata.length) {
      const end = Math.min(offset + BRIDGE_LIMITS.MAX_PAYLOAD, metadata.length);
      await post(BRIDGE.HEAD_META, stream, metadata.subarray(offset, end));
      offset = end;
    }
  }

  async function sendData(stream, bytes) {
    for (let offset = 0; offset < bytes.length; offset += BRIDGE_LIMITS.MAX_PAYLOAD) {
      await post(BRIDGE.DATA, stream, bytes.subarray(offset, offset + BRIDGE_LIMITS.MAX_PAYLOAD));
    }
  }

  async function runRequest(streamId, state) {
    const controller = new AbortController();
    state.abortController = controller;
    try {
      const body = state.bodyBytes > 0 ? concatChunks(state.bodyChunks, state.bodyBytes) : null;
      const metadata = validateMetadata(state.metadata);
      const input = {
        id: `webvm-provider-${streamId}`,
        method: metadata.method,
        url: metadata.url,
        headers: metadata.headers,
        body: body === null ? null : toBytes(body),
      };
      // Validate before entering the bridge so malformed requests never touch fetch.
      validateRequest(input);
      const response = await bridge.requestProvider(input, { signal: controller.signal });
      if (state.cancelled) {
        await response.body?.cancel().catch(() => {});
        await sendError(streamId, 'cancelled', 'provider request was cancelled');
        return;
      }
      await sendHead(streamId, response.status, response.headers);
      if (response.body) {
        const reader = response.body.getReader();
        for (;;) {
          if (state.cancelled) {
            await reader.cancel().catch(() => {});
            await sendError(streamId, 'cancelled', 'provider request was cancelled');
            return;
          }
          const { done, value } = await reader.read();
          if (done) break;
          if (state.cancelled) {
            await reader.cancel().catch(() => {});
            await sendError(streamId, 'cancelled', 'provider request was cancelled');
            return;
          }
          const bytes = value instanceof Uint8Array ? value : new Uint8Array(value);
          if (bytes.length > 0) await sendData(streamId, bytes);
        }
      }
      if (state.cancelled) {
        await sendError(streamId, 'cancelled', 'provider request was cancelled');
      } else {
        await post(BRIDGE.CLOSE, streamId);
      }
    } catch (error) {
      if (state.cancelled || errorCode(error) === 'cancelled') {
        await sendError(streamId, 'cancelled', 'provider request was cancelled');
      } else {
        await sendError(streamId, errorCode(error), error);
      }
    } finally {
      active.delete(streamId);
    }
  }

  function finalizeMetadata(state) {
    if (state.metaBytes !== state.metaExpected) return true;
    try {
      state.metadata = JSON.parse(decoder.decode(concatChunks(state.metaChunks, state.metaBytes)));
      state.metaChunks = [];
      return true;
    } catch {
      return false;
    }
  }

  function handleFrame(frame) {
    const { type, stream, payload } = frame;
    if (stream === 0 || stream > 65535) return;
    if (type === BRIDGE.CANCEL) {
      const state = active.get(stream);
      if (!state) {
        sendError(stream, 'cancelled', 'provider request was cancelled');
        return;
      }
      state.cancelled = true;
      if (!state.started) {
        active.delete(stream);
        sendError(stream, 'cancelled', 'provider request was cancelled');
        return;
      }
      state.abortController?.abort();
      return;
    }
    if (type === BRIDGE.OPEN) {
      if (active.has(stream) || payload.length < 4) {
        sendError(stream, 'invalid', 'duplicate or malformed provider open');
        return;
      }
      if (active.size >= BRIDGE_LIMITS.MAX_STREAMS) {
        sendError(stream, 'limit', 'too many provider bridge streams');
        return;
      }
      const expected = new DataView(payload.buffer, payload.byteOffset, 4).getUint32(0, false);
      if (expected === 0 || expected > BRIDGE_LIMITS.MAX_META_BYTES || payload.length - 4 > expected) {
        sendError(stream, 'invalid', 'provider metadata is invalid');
        return;
      }
      const state = {
        metaExpected: expected,
        metaChunks: [payload.slice(4)],
        metaBytes: payload.length - 4,
        metadata: null,
        bodyChunks: [],
        bodyBytes: 0,
        started: false,
        cancelled: false,
        abortController: null,
      };
      if (!finalizeMetadata(state)) {
        sendError(stream, 'invalid', 'provider metadata is invalid');
        return;
      }
      active.set(stream, state);
      return;
    }
    const state = active.get(stream);
    if (!state) return;
    if (type === BRIDGE.META) {
      if (state.started || state.metadata !== null
          || payload.length > state.metaExpected - state.metaBytes) {
        active.delete(stream);
        sendError(stream, 'invalid', 'provider metadata is invalid');
        return;
      }
      state.metaChunks.push(payload.slice());
      state.metaBytes += payload.length;
      if (!finalizeMetadata(state)) {
        active.delete(stream);
        sendError(stream, 'invalid', 'provider metadata is invalid');
      }
      return;
    }
    if (type === BRIDGE.BODY) {
      if (state.started || state.metadata === null) {
        active.delete(stream);
        sendError(stream, 'invalid', 'provider request body arrived before metadata');
        return;
      }
      if (payload.length > BRIDGE_LIMITS.MAX_BODY_BYTES - state.bodyBytes) {
        active.delete(stream);
        sendError(stream, 'limit', 'provider request body is too large');
        return;
      }
      if (payload.length > 0) {
        state.bodyChunks.push(payload.slice());
        state.bodyBytes += payload.length;
      }
      return;
    }
    if (type === BRIDGE.END) {
      if (state.started) return;
      if (state.metadata === null) {
        active.delete(stream);
        sendError(stream, 'invalid', 'provider metadata is incomplete');
        return;
      }
      state.started = true;
      void runRequest(stream, state);
    }
  }

  function feed(chunk) {
    if (closed) return;
    let frames;
    try {
      frames = decoderInstance.feed(chunk);
    } catch (error) {
      for (const stream of active.keys()) {
        void sendError(stream, 'invalid', error);
      }
      active.clear();
      return;
    }
    for (const frame of frames) handleFrame(frame);
  }

  function close() {
    if (closed) return;
    closed = true;
    for (const state of active.values()) {
      state.cancelled = true;
      state.abortController?.abort();
    }
    active.clear();
    bridge.close();
  }

  return Object.freeze({
    feed,
    close,
    stats: () => Object.freeze({ active: active.size, bridge: bridge.stats() }),
  });
}
