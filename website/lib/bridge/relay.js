import { BridgeError, ErrorCode, validateFrame } from './protocol.js';

/**
 * In-memory relay fixture for protocol tests. Sequence numbers belong to each
 * sender and are assigned on send. There is no TCP, UDP or DNS implementation
 * here; a real relay must implement those separately and pass the same frames.
 *
 * @param {{ maxQueuedFrames?: number }} [options]
 */
export function createFakeRelayPair({ maxQueuedFrames = 64 } = {}) {
  if (!Number.isSafeInteger(maxQueuedFrames) || maxQueuedFrames <= 0 || maxQueuedFrames > 1024) {
    throw new BridgeError(ErrorCode.INVALID, 'maxQueuedFrames must be between 1 and 1024');
  }
  const inbox = { client: [], server: [] };
  const sequence = { client: 0, server: 0 };
  const closed = { client: false, server: false };
  function endpoint(name) {
    const peer = name === 'client' ? 'server' : 'client';
    return Object.freeze({
      send(frame) {
        if (closed[name]) throw new BridgeError(ErrorCode.CANCELLED, 'relay endpoint is closed');
        if (closed[peer]) throw new BridgeError(ErrorCode.CANCELLED, 'relay peer is closed');
        if (inbox[peer].length >= maxQueuedFrames) {
          throw new BridgeError(ErrorCode.LIMIT, 'relay receive queue is full', { retryable: true });
        }
        const seq = sequence[name];
        const validated = validateFrame({ ...frame, seq });
        sequence[name] += 1;
        inbox[peer].push(validated);
      },
      receive() {
        return inbox[name].shift() ?? null;
      },
      queued: () => inbox[name].length,
      nextSequence: () => sequence[name],
      close() {
        closed[name] = true;
      },
    });
  }
  return Object.freeze({ client: endpoint('client'), server: endpoint('server') });
}
