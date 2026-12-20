import { BridgeError, ErrorCode, createHello, validateRequest } from './protocol.js';

/**
 * Explicit offline boundary: local work remains available, while external
 * requests are rejected without touching the network. It never reports HTTP
 * capability in its handshake.
 *
 * @param {{ generation: string }} options
 */
export function createOfflineBridge({ generation }) {
  if (typeof generation !== 'string' || !generation) {
    throw new BridgeError(ErrorCode.INVALID, 'generation is required');
  }
  const hello = createHello({ mode: 'offline', generation, capabilities: [] });
  let closed = false;
  return Object.freeze({
    hello,
    capabilities: () => Object.freeze([]),
    async requestProvider(input, { signal } = {}) {
      if (closed || signal?.aborted) {
        throw new BridgeError(ErrorCode.CANCELLED, 'request was cancelled');
      }
      validateRequest(input);
      throw new BridgeError(ErrorCode.OFFLINE, 'network access is disabled in offline mode');
    },
    close() {
      closed = true;
    },
    stats: () => Object.freeze({ active: 0, closed }),
  });
}
