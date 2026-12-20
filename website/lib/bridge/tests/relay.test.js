import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createFakeRelayPair } from '../relay.js';
import {
  BridgeError,
  DEFAULT_WINDOW,
  ErrorCode,
  FrameType,
  PROTOCOL_VERSION,
  createHello,
  parseHello,
  validateFrame,
} from '../protocol.js';

test('hello round-trips and rejects altered capabilities or future versions', () => {
  const hello = createHello({
    mode: 'direct',
    generation: 'gen-1',
    capabilities: ['http-request', 'dns'],
  });
  assert.deepEqual(parseHello(hello), hello);
  assert.deepEqual(hello.capabilities, ['dns', 'http-request']);
  assert.throws(
    () => parseHello({ ...hello, version: PROTOCOL_VERSION + 1 }),
    (error) => error.code === ErrorCode.UNSUPPORTED,
  );
  assert.throws(
    () => parseHello({ ...hello, capabilities: ['dns', 'dns'] }),
    (error) => error.code === ErrorCode.INVALID,
  );
});

test('every frame type crosses the fake relay with sender-local sequence numbers', () => {
  const { client, server } = createFakeRelayPair();
  const frames = [
    createHello({ mode: 'direct', generation: 'g', capabilities: ['http-request'] }),
    {
      type: FrameType.OPEN,
      id: 'op-1',
      method: 'POST',
      url: 'https://api.example.test/v1/responses',
      headers: { authorization: 'Bearer t' },
      body: new Uint8Array([1, 2, 3]),
    },
    { type: FrameType.HEADERS, id: 'op-1', status: 200, headers: [['content-type', 'text/event-stream']] },
    { type: FrameType.DATA, id: 'op-1', offset: 0, data: new Uint8Array([4, 5]) },
    { type: FrameType.CREDIT, id: 'op-1', bytes: 1024 },
    { type: FrameType.HALF_CLOSE, id: 'op-1' },
    { type: FrameType.CANCEL, id: 'op-1' },
    { type: FrameType.ERROR, id: 'op-1', code: 'network', message: 'failed', retryable: false },
    { type: FrameType.CLOSE, id: 'op-1' },
  ];
  for (const frame of frames) client.send(frame);
  for (let seq = 0; seq < frames.length; seq += 1) {
    assert.equal(server.receive().seq, seq);
  }
  assert.equal(server.receive(), null);
  server.send({ type: FrameType.CLOSE, id: 'op-1' });
  assert.equal(client.receive().seq, 0);
  assert.equal(client.nextSequence(), frames.length);
  assert.equal(server.nextSequence(), 1);
});

test('relay rejects unknown frames, malformed fields and unbounded messages', () => {
  const { client } = createFakeRelayPair();
  const invalid = [
    { type: 'unknown', id: 'op' },
    { type: FrameType.DATA, id: 'op', offset: 0, data: new Uint8Array(256 * 1024 + 1) },
    { type: FrameType.CREDIT, id: 'op', bytes: DEFAULT_WINDOW + 1 },
    { type: FrameType.CREDIT, id: 'op', bytes: 0 },
    { type: FrameType.HEADERS, id: 'op', status: 42, headers: [] },
    { type: FrameType.HEADERS, id: 'op', status: 200, headers: [['x', 'a\r\nb']] },
    { type: FrameType.ERROR, id: 'op', code: 'x', message: 'x'.repeat(513) },
    { type: FrameType.OPEN, id: 'op', method: 'GET', url: 'http://x.test/', headers: {}, body: null },
  ];
  for (const frame of invalid) {
    assert.throws(
      () => client.send(frame),
      (error) => error instanceof BridgeError && error.code === ErrorCode.INVALID,
      JSON.stringify(frame).slice(0, 100),
    );
  }
  assert.equal(client.nextSequence(), 0);
  assert.equal(client.queued(), 0);
  assert.equal(validateFrame({ type: FrameType.CANCEL, id: 'op', seq: 7 }).seq, 7);
});

test('relay queue applies backpressure and closed peers reject new frames', () => {
  const { client, server } = createFakeRelayPair({ maxQueuedFrames: 1 });
  client.send({ type: FrameType.CANCEL, id: 'op-1' });
  assert.throws(
    () => client.send({ type: FrameType.CANCEL, id: 'op-2' }),
    (error) => error.code === ErrorCode.LIMIT && error.retryable,
  );
  server.receive();
  client.send({ type: FrameType.CLOSE, id: 'op-1' });
  server.receive();
  server.close();
  assert.throws(
    () => client.send({ type: FrameType.CANCEL, id: 'op-1' }),
    (error) => error.code === ErrorCode.CANCELLED,
  );
});
