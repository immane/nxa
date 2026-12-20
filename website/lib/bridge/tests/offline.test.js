import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createOfflineBridge } from '../offline.js';
import { BridgeError, ErrorCode } from '../protocol.js';

const validRequest = {
  id: 'req-1',
  method: 'GET',
  url: 'https://api.example.test/v1/models',
  headers: {},
  body: null,
};

test('offline advertises no external capabilities and rejects requests locally', async () => {
  const b = createOfflineBridge({ generation: 'gen-offline' });
  assert.deepEqual(b.hello, {
    type: 'hello',
    version: 1,
    mode: 'offline',
    generation: 'gen-offline',
    capabilities: [],
  });
  assert.deepEqual(b.capabilities(), []);
  await assert.rejects(
    b.requestProvider(validRequest),
    (error) => error instanceof BridgeError && error.code === ErrorCode.OFFLINE,
  );
  b.close();
  await assert.rejects(
    b.requestProvider(validRequest),
    (error) => error.code === ErrorCode.CANCELLED,
  );
  assert.deepEqual(b.stats(), { active: 0, closed: true });
});

test('offline still validates malformed requests', async () => {
  const b = createOfflineBridge({ generation: 'gen-offline' });
  await assert.rejects(
    b.requestProvider({ ...validRequest, url: 'file:///etc/passwd' }),
    (error) => error.code === ErrorCode.INVALID,
  );
});
