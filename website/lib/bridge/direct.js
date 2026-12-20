import {
  BridgeError,
  DEFAULT_WINDOW,
  ErrorCode,
  MAX_FRAME_BYTES,
  MAX_REQUEST_BYTES,
  createHello,
  validateRequest,
} from './protocol.js';

const REDIRECT_STATUSES = new Set([301, 302, 303, 307, 308]);
const PRIVATE_HEADERS = new Set([
  'connection',
  'content-length',
  'cookie',
  'cookie2',
  'host',
  'origin',
  'proxy-authorization',
  'proxy-connection',
  'referer',
  'set-cookie',
  'transfer-encoding',
  'upgrade',
]);

function parseAllowedOrigins(values) {
  if (!Array.isArray(values) || values.length === 0) {
    throw new BridgeError(ErrorCode.INVALID, 'allowedOrigins must contain at least one origin');
  }
  const origins = new Set();
  for (const input of values) {
    let url;
    try {
      url = new URL(input);
    } catch (cause) {
      throw new BridgeError(ErrorCode.INVALID, `invalid allowed origin: ${String(input)}`, { cause });
    }
    if (url.protocol !== 'https:' || url.username || url.password || url.pathname !== '/'
        || url.search || url.hash) {
      throw new BridgeError(ErrorCode.INVALID, `allowed origin must be a bare HTTPS origin: ${String(input)}`);
    }
    origins.add(url.origin);
  }
  return origins;
}

function isPrivateHeader(name) {
  return PRIVATE_HEADERS.has(name) || name.startsWith('proxy-') || name.startsWith('sec-')
    || name.startsWith('x-forwarded-');
}

function copyHeaders(input) {
  const entries = [];
  for (const [name, value] of input) {
    const lower = name.toLowerCase();
    if (isPrivateHeader(lower)) continue;
    if (entries.length >= 256 || value.length > 16 * 1024) continue;
    entries.push([lower, value]);
  }
  return new Headers(entries);
}

/**
 * Create the trusted provider HTTP path. This is deliberately not a generic
 * guest socket: arbitrary shell traffic uses a different channel and needs
 * separate admission. The fetch implementation is injectable for fixtures.
 *
 * @param {{
 *   allowedOrigins: string[],
 *   generation: string,
 *   fetchImpl?: typeof fetch,
 *   timeoutMs?: number,
 *   maxConcurrent?: number,
 *   maxResponseBytes?: number,
 *   now?: () => number,
 * }} options
 */
export function createDirectBridge(options) {
  const fetchImpl = options.fetchImpl ?? globalThis.fetch;
  if (typeof fetchImpl !== 'function') {
    throw new BridgeError(ErrorCode.UNSUPPORTED, 'this browser does not provide fetch');
  }
  if (typeof options.generation !== 'string' || !options.generation) {
    throw new BridgeError(ErrorCode.INVALID, 'generation is required');
  }
  const origins = parseAllowedOrigins(options.allowedOrigins);
  const timeoutMs = options.timeoutMs ?? 10 * 60_000;
  const maxConcurrent = options.maxConcurrent ?? 4;
  const maxResponseBytes = options.maxResponseBytes ?? 32 * 1024 * 1024;
  if (!Number.isSafeInteger(timeoutMs) || timeoutMs <= 0 || timeoutMs > 10 * 60_000
      || !Number.isSafeInteger(maxConcurrent) || maxConcurrent <= 0 || maxConcurrent > 32
      || !Number.isSafeInteger(maxResponseBytes) || maxResponseBytes <= 0
      || maxResponseBytes > 512 * 1024 * 1024) {
    throw new BridgeError(ErrorCode.INVALID, 'invalid direct bridge limits');
  }

  const hello = createHello({
    mode: 'direct',
    generation: options.generation,
    capabilities: ['http-request'],
  });
  const requests = new Set();
  let active = 0;
  let closed = false;

  function cancel(reason) {
    for (const controller of requests) controller.abort(reason);
    requests.clear();
  }

  async function requestProvider(input, { signal } = {}) {
    if (closed) throw new BridgeError(ErrorCode.CANCELLED, 'bridge is closed');
    if (signal?.aborted) throw new BridgeError(ErrorCode.CANCELLED, 'request was cancelled');
    const request = validateRequest(input);
    const url = new URL(request.url);
    if (!origins.has(url.origin)) {
      throw new BridgeError(ErrorCode.DENIED, `origin is not admitted: ${url.origin}`);
    }
    const headers = {};
    for (const [name, value] of request.headers) {
      if (isPrivateHeader(name)) {
        throw new BridgeError(ErrorCode.DENIED, `header is not allowed on this channel: ${name}`);
      }
      headers[name] = value;
    }
    if (active >= maxConcurrent) {
      throw new BridgeError(ErrorCode.LIMIT, 'too many concurrent bridge requests', { retryable: true });
    }
    active += 1;
    const controller = new AbortController();
    requests.add(controller);
    let released = false;
    let idleTimer;
    const deadline = setTimeout(() => {
      controller.abort(new BridgeError(ErrorCode.TIMEOUT, `request exceeded ${timeoutMs} ms`));
    }, timeoutMs);
    // Headers and each nonempty chunk renew only the idle window, never the deadline.
    function noteProgress() {
      clearTimeout(idleTimer);
      if (released) return;
      idleTimer = setTimeout(() => {
        controller.abort(new BridgeError(ErrorCode.TIMEOUT, 'provider idle for 60 seconds'));
      }, 60_000);
    }
    const release = () => {
      if (released) return;
      released = true;
      clearTimeout(idleTimer);
      clearTimeout(deadline);
      signal?.removeEventListener('abort', onAbort);
      requests.delete(controller);
      active -= 1;
    };
    function onAbort() {
      controller.abort(new BridgeError(ErrorCode.CANCELLED, 'request was cancelled'));
    }
    signal?.addEventListener('abort', onAbort, { once: true });
    controller.signal.addEventListener('abort', release, { once: true });
    noteProgress();

    let response;
    try {
      response = await fetchImpl(request.url, {
        method: request.method,
        headers,
        body: request.body,
        credentials: 'omit',
        redirect: 'manual',
        cache: 'no-store',
        signal: controller.signal,
      });
    } catch (cause) {
      release();
      if (controller.signal.reason instanceof BridgeError) throw controller.signal.reason;
      if (signal?.aborted) throw new BridgeError(ErrorCode.CANCELLED, 'request was cancelled', { cause });
      throw new BridgeError(ErrorCode.NETWORK, 'network request failed', { retryable: false, cause });
    }

    if (response.type === 'opaqueredirect' || response.status === 0
        || REDIRECT_STATUSES.has(response.status) || (response.status >= 300 && response.status < 400)) {
      await response.body?.cancel().catch(() => {});
      release();
      throw new BridgeError(ErrorCode.DENIED, 'redirects are not followed; configure the final origin explicitly');
    }
    if (!Number.isInteger(response.status) || response.status < 100 || response.status > 599) {
      await response.body?.cancel().catch(() => {});
      release();
      throw new BridgeError(ErrorCode.NETWORK, 'response has an invalid status');
    }

    const responseHeaders = copyHeaders(response.headers);
    const body = response.body;
    if (body === null) {
      release();
      return Object.freeze({ status: response.status, headers: responseHeaders, body: null });
    }

    // Pull only when the consumer asks, so a slow SSE reader applies backpressure
    // to the browser stream. The request slot stays occupied until the body ends.
    noteProgress();
    const reader = body.getReader();
    let received = 0;
    let done = false;
    const finish = () => {
      if (done) return;
      done = true;
      release();
    };
    const stream = new ReadableStream({
      async pull(streamController) {
        let chunk;
        try {
          chunk = await reader.read();
        } catch (cause) {
          finish();
          if (controller.signal.reason instanceof BridgeError) {
            streamController.error(controller.signal.reason);
          } else if (signal?.aborted) {
            streamController.error(new BridgeError(ErrorCode.CANCELLED, 'request was cancelled', { cause }));
          } else {
            streamController.error(new BridgeError(ErrorCode.NETWORK, 'response stream failed', { cause }));
          }
          return;
        }
        if (chunk.done) {
          finish();
          streamController.close();
          return;
        }
        const bytes = chunk.value instanceof Uint8Array ? chunk.value : new Uint8Array(chunk.value);
        received += bytes.byteLength;
        if (received > maxResponseBytes) {
          finish();
          controller.abort(new BridgeError(ErrorCode.LIMIT, 'response exceeded the byte limit'));
          await reader.cancel().catch(() => {});
          streamController.error(new BridgeError(ErrorCode.LIMIT, 'response exceeded the byte limit'));
          return;
        }
        if (bytes.byteLength > 0) noteProgress();
        streamController.enqueue(bytes);
      },
      async cancel() {
        finish();
        controller.abort(new BridgeError(ErrorCode.CANCELLED, 'response body was cancelled'));
        await reader.cancel().catch(() => {});
      },
    }, { highWaterMark: 0 });

    return Object.freeze({ status: response.status, headers: responseHeaders, body: stream });
  }

  function close() {
    if (closed) return;
    closed = true;
    cancel(new BridgeError(ErrorCode.CANCELLED, 'bridge is closed'));
  }

  return Object.freeze({
    hello,
    capabilities: () => Object.freeze([...hello.capabilities]),
    requestProvider,
    close,
    stats: () => Object.freeze({ active, closed }),
  });
}

export const LIMITS = Object.freeze({
  maxFrameBytes: MAX_FRAME_BYTES,
  maxRequestBytes: MAX_REQUEST_BYTES,
  defaultWindow: DEFAULT_WINDOW,
});
