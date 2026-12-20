/**
 * Versioned boundary between the browser broker and the guest network adapter.
 * This module contains data and validation only; it performs no I/O.
 */

export const PROTOCOL_VERSION = 1;
export const MAX_FRAME_BYTES = 256 * 1024;
export const MAX_REQUEST_BYTES = 8 * 1024 * 1024;
export const DEFAULT_WINDOW = 256 * 1024;

export const FrameType = Object.freeze({
  HELLO: 'hello',
  OPEN: 'open',
  HEADERS: 'headers',
  DATA: 'data',
  CREDIT: 'credit',
  HALF_CLOSE: 'half-close',
  CANCEL: 'cancel',
  ERROR: 'error',
  CLOSE: 'close',
});

export const ErrorCode = Object.freeze({
  OFFLINE: 'offline',
  DENIED: 'denied',
  UNSUPPORTED: 'unsupported',
  INVALID: 'invalid',
  LIMIT: 'limit',
  TIMEOUT: 'timeout',
  CANCELLED: 'cancelled',
  NETWORK: 'network',
  QUOTA: 'quota',
});

export class BridgeError extends Error {
  /**
   * @param {string} code
   * @param {string} message
   * @param {{ retryable?: boolean, cause?: unknown }} [options]
   */
  constructor(code, message, options = {}) {
    super(message, options.cause === undefined ? undefined : { cause: options.cause });
    this.name = 'BridgeError';
    this.code = code;
    this.retryable = options.retryable ?? false;
  }
}

/**
 * @param {unknown} value
 * @param {string} field
 * @returns {asserts value is Record<string, any>}
 */
function requireObject(value, field) {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) {
    throw new BridgeError(ErrorCode.INVALID, `${field} must be an object`);
  }
}

/**
 * @param {string} value
 * @param {number} max
 * @param {string} field
 */
export function assertBoundedString(value, max, field) {
  if (typeof value !== 'string' || value.length === 0 || value.length > max) {
    throw new BridgeError(ErrorCode.INVALID, `${field} must be a non-empty string of at most ${max} characters`);
  }
  return value;
}

/**
 * @param {unknown} value
 * @param {number} max
 * @param {string} field
 * @returns {asserts value is Uint8Array}
 */
export function assertBytes(value, max, field) {
  if (!(value instanceof Uint8Array) || value.byteLength > max) {
    throw new BridgeError(ErrorCode.INVALID, `${field} must be bytes of at most ${max} bytes`);
  }
  return value;
}

/**
 * @param {unknown} value
 * @param {number} max
 * @param {string} field
 * @returns {asserts value is number}
 */
export function assertInteger(value, max, field) {
  if (!Number.isSafeInteger(value) || value < 0 || value > max) {
    throw new BridgeError(ErrorCode.INVALID, `${field} must be an integer between 0 and ${max}`);
  }
  return value;
}

/**
 * Create a handshake without exposing implementation details to the guest.
 * @param {{ mode: string, capabilities: string[], generation: string }} input
 */
export function createHello({ mode, capabilities, generation }) {
  assertBoundedString(mode, 32, 'mode');
  assertBoundedString(generation, 128, 'generation');
  if (!Array.isArray(capabilities) || capabilities.length > 32) {
    throw new BridgeError(ErrorCode.INVALID, 'capabilities must contain at most 32 entries');
  }
  for (const capability of capabilities) {
    assertBoundedString(capability, 64, 'capability');
  }
  return Object.freeze({
    type: FrameType.HELLO,
    version: PROTOCOL_VERSION,
    mode,
    generation,
    capabilities: Object.freeze([...new Set(capabilities)].sort()),
  });
}

/**
 * Reject unknown protocol versions and malformed or duplicate capability lists.
 * @param {unknown} value
 */
export function parseHello(value) {
  requireObject(value, 'hello');
  if (value.type !== FrameType.HELLO) {
    throw new BridgeError(ErrorCode.INVALID, 'expected a hello frame');
  }
  if (value.version !== PROTOCOL_VERSION) {
    throw new BridgeError(ErrorCode.UNSUPPORTED, `unsupported bridge protocol version ${String(value.version)}`);
  }
  const hello = createHello({
    mode: value.mode,
    generation: value.generation,
    capabilities: value.capabilities,
  });
  if (value.capabilities.length !== hello.capabilities.length
      || new Set(value.capabilities).size !== value.capabilities.length) {
    throw new BridgeError(ErrorCode.INVALID, 'capabilities must be unique');
  }
  return hello;
}

/**
 * Validate a structured HTTP request before a bridge handles it. URLs are
 * parsed by the caller's URL implementation; no ambient credentials exist.
 * @param {unknown} request
 */
export function validateRequest(request) {
  requireObject(request, 'request');
  const id = assertBoundedString(request.id, 128, 'request.id');
  if (!['GET', 'HEAD', 'POST', 'PUT', 'PATCH', 'DELETE'].includes(request.method)) {
    throw new BridgeError(ErrorCode.INVALID, 'request.method is not supported');
  }
  let url;
  try {
    url = new URL(request.url);
  } catch (cause) {
    throw new BridgeError(ErrorCode.INVALID, 'request.url is not a valid URL', { cause });
  }
  if (url.protocol !== 'https:') {
    throw new BridgeError(ErrorCode.INVALID, 'request.url must use HTTPS');
  }
  if (url.username || url.password || url.hash) {
    throw new BridgeError(ErrorCode.INVALID, 'request.url must not contain credentials or a fragment');
  }
  const headers = request.headers ?? {};
  requireObject(headers, 'request.headers');
  const normalized = [];
  for (const [name, value] of Object.entries(headers)) {
    const lower = name.toLowerCase();
    assertBoundedString(name, 128, 'header name');
    if (!/^[!#$%&'*+.^_`|~0-9a-z-]+$/.test(lower)) {
      throw new BridgeError(ErrorCode.INVALID, `invalid header name: ${name}`);
    }
    if (typeof value !== 'string' || value.length > 16 * 1024 || /[\r\n\0]/.test(value)) {
      throw new BridgeError(ErrorCode.INVALID, `invalid value for header ${name}`);
    }
    normalized.push([lower, value]);
  }
  const body = request.body ?? null;
  if (body !== null) {
    assertBytes(body, MAX_REQUEST_BYTES, 'request.body');
  }
  if (!['POST', 'PUT', 'PATCH'].includes(request.method) && body !== null) {
    throw new BridgeError(ErrorCode.INVALID, 'request.body is only allowed for POST, PUT and PATCH');
  }
  return Object.freeze({
    id,
    method: request.method,
    url: url.href,
    headers: Object.freeze(normalized),
    body,
  });
}

/**
 * Validate one relay frame. Sequence numbers and credits are connection-scoped.
 * @param {unknown} frame
 */
export function validateFrame(frame) {
  requireObject(frame, 'frame');
  assertBoundedString(frame.type, 32, 'frame.type');
  assertInteger(frame.seq, Number.MAX_SAFE_INTEGER, 'frame.seq');
  if (!Object.values(FrameType).includes(frame.type)) {
    throw new BridgeError(ErrorCode.INVALID, `unknown frame type: ${frame.type}`);
  }
  if (frame.type === FrameType.HELLO) {
    parseHello(frame);
    return frame;
  }
  assertBoundedString(frame.id, 128, 'frame.id');
  switch (frame.type) {
    case FrameType.OPEN:
      validateRequest({ ...frame, id: frame.id });
      break;
    case FrameType.HEADERS:
      assertInteger(frame.status, 599, 'frame.status');
      if (frame.status < 100) {
        throw new BridgeError(ErrorCode.INVALID, 'frame.status must be a valid HTTP status');
      }
      if (!Array.isArray(frame.headers) || frame.headers.length > 256) {
        throw new BridgeError(ErrorCode.INVALID, 'frame.headers must contain at most 256 entries');
      }
      for (const entry of frame.headers) {
        if (!Array.isArray(entry) || entry.length !== 2) {
          throw new BridgeError(ErrorCode.INVALID, 'each header must be a name/value pair');
        }
        assertBoundedString(entry[0], 128, 'header name');
        if (typeof entry[1] !== 'string' || entry[1].length > 16 * 1024 || /[\r\n\0]/.test(entry[1])) {
          throw new BridgeError(ErrorCode.INVALID, 'invalid header value');
        }
      }
      break;
    case FrameType.DATA:
      assertBytes(frame.data, MAX_FRAME_BYTES, 'frame.data');
      assertInteger(frame.offset, Number.MAX_SAFE_INTEGER, 'frame.offset');
      break;
    case FrameType.CREDIT:
      // Credits are at most one window; the sender may not amplify them.
      assertInteger(frame.bytes, DEFAULT_WINDOW, 'frame.bytes');
      if (frame.bytes === 0) {
        throw new BridgeError(ErrorCode.INVALID, 'frame.bytes must be positive');
      }
      break;
    case FrameType.CANCEL:
    case FrameType.HALF_CLOSE:
    case FrameType.CLOSE:
      break;
    case FrameType.ERROR:
      assertBoundedString(frame.code, 64, 'frame.code');
      if (typeof frame.message !== 'string' || frame.message.length > 512) {
        throw new BridgeError(ErrorCode.INVALID, 'frame.message must be at most 512 characters');
      }
      break;
    default:
      throw new BridgeError(ErrorCode.INVALID, `unhandled frame type: ${frame.type}`);
  }
  return frame;
}
