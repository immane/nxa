// Browser-local checkpoint generations for the WebVM demo.
//
// Metadata and the committed generation pointer live in IndexedDB so pointer
// updates are atomic. Large state/workspace blobs live in OPFS when available,
// with an IndexedDB blob fallback. Nothing here sends data off the origin.

export const CHECKPOINT_FORMAT_VERSION = 1;
export const CHECKPOINT_DB_NAME = 'nxa-webvm-checkpoints';
export const CHECKPOINT_OPFS_DIR = 'nxa-webvm-checkpoints';

const encoder = new TextEncoder();
const NAMESPACE_PATTERN = /^[A-Za-z0-9._-]{1,64}$/;
const TEXT_KIND = /^[A-Za-z0-9._-]{1,64}$/;

export class CheckpointError extends Error {
  constructor(code, message) {
    super(message);
    this.name = 'CheckpointError';
    this.code = code;
  }
}

function canonicalValue(value) {
  if (Array.isArray(value)) return value.map(canonicalValue);
  if (value && typeof value === 'object') {
    const output = {};
    for (const key of Object.keys(value).sort()) output[key] = canonicalValue(value[key]);
    return output;
  }
  return value;
}

export function canonicalIdentity(identity) {
  return JSON.stringify(canonicalValue(identity));
}

export function normalizeConfigIdentity(config) {
  return {
    checkpointFormat: CHECKPOINT_FORMAT_VERSION,
    guestBuildId: config.guestBuildId,
    protocolVersion: config.protocolVersion,
    v86: {
      moduleUrl: config.v86.moduleUrl,
      wasmUrl: config.v86.wasmUrl,
      biosUrl: config.v86.biosUrl,
      vgaBiosUrl: config.v86.vgaBiosUrl,
    },
    kernelUrl: config.kernelUrl,
    initrdUrl: config.initrdUrl,
    kernelSha256: config.kernelSha256 ?? null,
    initrdSha256: config.initrdSha256 ?? null,
    cmdline: config.cmdline,
    memoryBytes: config.memoryBytes,
    vgaMemoryBytes: config.vgaMemoryBytes,
    package: {
      bytes: config.package.bytes,
      sha256: config.package.sha256,
    },
  };
}

function asBytes(value) {
  if (value instanceof Uint8Array) return value;
  if (value instanceof ArrayBuffer) return new Uint8Array(value);
  if (ArrayBuffer.isView(value)) return new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
  throw new TypeError('checkpoint payload must be bytes');
}

function asArrayBuffer(value) {
  const bytes = asBytes(value);
  if (bytes.byteOffset === 0 && bytes.byteLength === bytes.buffer.byteLength) return bytes.buffer;
  return bytes.slice().buffer;
}

function hex(bytes) {
  let output = '';
  for (const byte of bytes) output += byte.toString(16).padStart(2, '0');
  return output;
}

async function sha256(bytes) {
  const digest = await globalThis.crypto.subtle.digest('SHA-256', bytes);
  return hex(new Uint8Array(digest));
}

function randomGenerationId() {
  const random = globalThis.crypto?.randomUUID
    ? globalThis.crypto.randomUUID().replaceAll('-', '').slice(0, 12)
    : Math.random().toString(36).slice(2, 14);
  return `g-${Date.now().toString(36)}-${random}`;
}

function validateNamespace(namespace) {
  if (typeof namespace !== 'string' || !NAMESPACE_PATTERN.test(namespace)) {
    throw new CheckpointError('invalid', 'invalid checkpoint namespace');
  }
  return namespace;
}

function isQuotaError(error) {
  return error?.name === 'QuotaExceededError'
    || error?.code === 22
    || error?.code === 1014
    || error?.code === 'QUOTA_EXCEEDED';
}

function mapStorageError(error, fallbackCode = 'storage') {
  if (error instanceof CheckpointError) return error;
  if (isQuotaError(error)) return new CheckpointError('quota', 'browser storage quota exceeded');
  return new CheckpointError(fallbackCode, 'browser storage operation failed');
}

function requestResult(request) {
  return new Promise((resolve, reject) => {
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error ?? new Error('IndexedDB request failed'));
  });
}

function transactionDone(transaction) {
  return new Promise((resolve, reject) => {
    transaction.oncomplete = () => resolve();
    transaction.onabort = () => reject(transaction.error ?? new Error('IndexedDB transaction aborted'));
    transaction.onerror = () => reject(transaction.error ?? new Error('IndexedDB transaction failed'));
  });
}

async function openDatabase(factory, dbName) {
  if (!factory) throw new CheckpointError('unavailable', 'IndexedDB is unavailable');
  const request = factory.open(dbName, 1);
  request.onupgradeneeded = () => {
    const db = request.result;
    if (!db.objectStoreNames.contains('namespaces')) db.createObjectStore('namespaces', { keyPath: 'namespace' });
    if (!db.objectStoreNames.contains('blobs')) db.createObjectStore('blobs', { keyPath: 'key' });
  };
  const db = await requestResult(request);
  return db;
}

export class CheckpointStore {
  constructor({
    namespace = 'default',
    dbName = CHECKPOINT_DB_NAME,
    opfsDirectory = CHECKPOINT_OPFS_DIR,
    indexedDB = globalThis.indexedDB,
    locks = globalThis.navigator?.locks,
    storageManager = globalThis.navigator?.storage,
    crudHooks = {},
  } = {}) {
    this.namespace = validateNamespace(namespace);
    this.dbName = dbName;
    this.opfsDirectory = opfsDirectory;
    this._indexedDB = indexedDB;
    this._locks = locks;
    this._storageManager = storageManager;
    this._hooks = crudHooks && typeof crudHooks === 'object' ? crudHooks : {};
    this._db = null;
    this._opfsDir = null;
    this._blobMode = 'indexeddb';
    this._releaseLock = null;
    this._lockRequest = null;
    this._lockError = null;
    this._closed = false;
  }

  static async open(options = {}) {
    const store = new CheckpointStore(options);
    await store.open();
    return store;
  }

  async open() {
    if (this._db) return this;
    this._db = await openDatabase(this._indexedDB, this.dbName);
    try {
      const root = await globalThis.navigator?.storage?.getDirectory?.();
      if (root) {
        const top = await root.getDirectoryHandle(this.opfsDirectory, { create: true });
        this._opfsDir = await top.getDirectoryHandle(this.namespace, { create: true });
        this._blobMode = 'opfs';
      }
    } catch {
      this._opfsDir = null;
      this._blobMode = 'indexeddb';
    }
    return this;
  }

  async close() {
    this._closed = true;
    await this.releaseWriterLock();
    if (this._db) {
      try {
        this._db.close();
      } catch {}
      this._db = null;
    }
    this._opfsDir = null;
  }

  get storageKind() {
    return this._blobMode;
  }

  get namespaceName() {
    return this.namespace;
  }

  get lockError() {
    return this._lockError;
  }

  async acquireWriterLock() {
    if (this._releaseLock) return true;
    if (!this._locks || typeof this._locks.request !== 'function') {
      this._lockError = new CheckpointError('unsupported', 'Web Locks API is unavailable');
      return false;
    }
    let resolveResult;
    const result = new Promise((resolve) => { resolveResult = resolve; });
    let settled = false;
    const finish = (value) => {
      if (settled) return;
      settled = true;
      resolveResult(value);
    };
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    try {
      this._lockRequest = this._locks.request(
        `nxa-webvm-checkpoint:${this.namespace}`,
        { mode: 'exclusive', ifAvailable: true },
        async (lock) => {
          if (!lock) {
            finish(false);
            return;
          }
          this._releaseLock = release;
          finish(true);
          await held;
        },
      ).catch((error) => {
        this._lockError = error;
        finish(false);
      });
      const acquired = await result;
      if (!acquired) {
        this._releaseLock = null;
        this._lockError = this._lockError ?? new CheckpointError('locked', 'workspace is open in another tab');
      }
      return acquired;
    } catch (error) {
      this._lockError = error;
      return false;
    }
  }

  async releaseWriterLock() {
    const release = this._releaseLock;
    if (!release) return;
    this._releaseLock = null;
    release();
    await this._lockRequest?.catch(() => {});
    this._lockRequest = null;
  }

  async _readMeta() {
    const store = this._db.transaction('namespaces', 'readonly').objectStore('namespaces');
    const found = await requestResult(store.get(this.namespace));
    if (found && found.generations && typeof found.generations === 'object') {
      return found;
    }
    return { namespace: this.namespace, pointer: { current: null, previous: null }, generations: {} };
  }

  async _writeMeta(meta) {
    const updated = { ...meta, namespace: this.namespace, updatedAt: Date.now() };
    const transaction = this._db.transaction('namespaces', 'readwrite');
    transaction.objectStore('namespaces').put(updated);
    await transactionDone(transaction);
    return updated;
  }

  async _checkQuota(requiredBytes) {
    if (!this._storageManager?.estimate) return;
    try {
      const estimate = await this._storageManager.estimate();
      if (Number.isFinite(estimate?.quota) && Number.isFinite(estimate?.usage)
          && estimate.quota - estimate.usage < requiredBytes) {
        throw new CheckpointError('quota', 'browser storage quota exceeded');
      }
    } catch (error) {
      if (error instanceof CheckpointError) throw error;
    }
  }

  _blobKey(name) {
    if (typeof name !== 'string' || !TEXT_KIND.test(name)) throw new CheckpointError('invalid', 'invalid blob name');
    return `${this.namespace}:${name}`;
  }

  _blobNames(generationId) {
    if (typeof generationId !== 'string' || !TEXT_KIND.test(generationId)) {
      throw new CheckpointError('invalid', 'invalid generation id');
    }
    return {
      state: `${generationId}-state.bin`,
      workspace: `${generationId}-workspace.bin`,
    };
  }

  async _writeRawBlob(name, bytes) {
    if (this._hooks.beforeWrite) await this._hooks.beforeWrite({ name, bytes });
    try {
      if (this._opfsDir) {
        const handle = await this._opfsDir.getFileHandle(name, { create: true });
        const writable = await handle.createWritable();
        try {
          await writable.write(bytes);
          await writable.close();
        } catch (error) {
          try { await writable.abort(); } catch {}
          throw error;
        }
      } else {
        const transaction = this._db.transaction('blobs', 'readwrite');
        transaction.objectStore('blobs').put({ key: this._blobKey(name), bytes });
        await transactionDone(transaction);
      }
    } catch (error) {
      throw mapStorageError(error, 'write');
    }
  }

  async _readRawBlob(name, storage) {
    if (storage === 'indexeddb' || !this._opfsDir) {
      if (storage === 'opfs' && !this._opfsDir) {
        throw new CheckpointError('storage', 'OPFS blob backend is unavailable');
      }
      if (!this._opfsDir || storage === 'indexeddb') {
        const transaction = this._db.transaction('blobs', 'readonly');
        const record = await requestResult(transaction.objectStore('blobs').get(this._blobKey(name)));
        if (!record) throw new CheckpointError('corrupt', 'checkpoint blob is missing');
        return asArrayBuffer(record.bytes);
      }
    }
    try {
      const handle = await this._opfsDir.getFileHandle(name);
      const file = await handle.getFile();
      return await file.arrayBuffer();
    } catch (error) {
      if (error instanceof CheckpointError) throw error;
      throw new CheckpointError('corrupt', 'checkpoint blob is missing');
    }
  }

  async _deleteRawBlob(name, storage) {
    try {
      if (storage === 'opfs' && this._opfsDir) {
        await this._opfsDir.removeEntry(name);
      } else {
        const transaction = this._db.transaction('blobs', 'readwrite');
        transaction.objectStore('blobs').delete(this._blobKey(name));
        await transactionDone(transaction);
      }
    } catch {}
  }

  async _verifyStoredBlob(record) {
    const bytes = await this._readRawBlob(record.name, record.storage);
    if (bytes.byteLength !== record.bytes) throw new CheckpointError('corrupt', 'checkpoint blob length mismatch');
    if (await sha256(bytes) !== record.sha256) throw new CheckpointError('corrupt', 'checkpoint blob checksum mismatch');
    return bytes;
  }

  async _stageBlob(kind, bytes) {
    const payload = asArrayBuffer(bytes);
    const digest = await sha256(payload);
    const name = this._blobNames(this._pendingId)[kind];
    const record = {
      name,
      bytes: payload.byteLength,
      sha256: digest,
      storage: this._blobMode,
    };
    await this._writeRawBlob(name, payload);
    try {
      await this._verifyStoredBlob(record);
    } catch (error) {
      await this._deleteRawBlob(name, record.storage);
      throw error;
    }
    return { record, payload };
  }

  async stageGeneration({ identity, stateBytes, workspaceBytes, metadata = {} }) {
    if (!this._db) throw new CheckpointError('unavailable', 'checkpoint store is not open');
    const state = asArrayBuffer(stateBytes);
    const workspace = asArrayBuffer(workspaceBytes);
    const required = state.byteLength + workspace.byteLength;
    if (required <= 0) throw new CheckpointError('invalid', 'checkpoint payload is empty');
    await this._checkQuota(required);
    const id = randomGenerationId();
    this._pendingId = id;
    const blobs = [];
    try {
      const stateBlob = await this._stageBlob('state', state);
      blobs.push(stateBlob.record.name);
      const workspaceBlob = await this._stageBlob('workspace', workspace);
      blobs.push(workspaceBlob.record.name);
      const meta = {
        id,
        format: CHECKPOINT_FORMAT_VERSION,
        createdAt: Date.now(),
        identity,
        state: stateBlob.record,
        workspace: workspaceBlob.record,
        metadata: metadata && typeof metadata === 'object' && !Array.isArray(metadata) ? metadata : {},
      };
      return { id, meta, blobs };
    } catch (error) {
      for (const name of blobs) await this._deleteRawBlob(name, this._blobMode);
      throw error instanceof CheckpointError ? error : mapStorageError(error, 'write');
    } finally {
      this._pendingId = null;
    }
  }

  async commitGeneration(staged, { previousId = null, maxGenerations = 2 } = {}) {
    if (!staged?.id || !staged?.meta) throw new CheckpointError('invalid', 'staged checkpoint is invalid');
    const meta = await this._readMeta();
    const generations = { ...meta.generations, [staged.id]: staged.meta };
    let previous = previousId ?? meta.pointer.current ?? null;
    if (previous === staged.id) previous = null;
    const keep = new Set([staged.id, previous].filter(Boolean));
    const now = Date.now();
    const ordered = Object.values(generations)
      .filter((generation) => generation && typeof generation.id === 'string')
      .sort((left, right) => (right.createdAt ?? 0) - (left.createdAt ?? 0));
    for (const generation of ordered) {
      if (keep.size >= Math.max(2, maxGenerations)) break;
      keep.add(generation.id);
    }
    const nextGenerations = {};
    const removed = [];
    for (const [id, generation] of Object.entries(generations)) {
      if (keep.has(id)) nextGenerations[id] = generation;
      else removed.push(generation);
    }
    const next = {
      ...meta,
      pointer: { current: staged.id, previous: previous && keep.has(previous) ? previous : null },
      generations: nextGenerations,
      updatedAt: now,
    };
    if (this._hooks.beforeCommit) await this._hooks.beforeCommit({ staged, meta: next });
    await this._writeMeta(next);
    for (const generation of removed) {
      for (const blob of [generation.state, generation.workspace]) {
        if (blob?.name) await this._deleteRawBlob(blob.name, blob.storage);
      }
    }
    return staged.meta;
  }

  async discardStaged(staged) {
    if (!staged?.meta) return;
    for (const blob of [staged.meta.state, staged.meta.workspace]) {
      if (blob?.name) await this._deleteRawBlob(blob.name, blob.storage);
    }
  }

  async saveGeneration(options) {
    const staged = await this.stageGeneration(options);
    try {
      return await this.commitGeneration(staged, options);
    } catch (error) {
      await this.discardStaged(staged);
      throw error instanceof CheckpointError ? error : mapStorageError(error, 'write');
    }
  }

  async cleanupOrphans() {
    const meta = await this._readMeta();
    const keep = new Set();
    for (const generation of Object.values(meta.generations)) {
      if (generation?.state?.name) keep.add(generation.state.name);
      if (generation?.workspace?.name) keep.add(generation.workspace.name);
    }
    const names = new Set();
    if (this._opfsDir) {
      try {
        for await (const [name, handle] of this._opfsDir.entries()) {
          if (handle.kind === 'file') names.add({ name, storage: 'opfs' });
        }
      } catch {}
    }
    const transaction = this._db.transaction('blobs', 'readonly');
    const keys = await requestResult(transaction.objectStore('blobs').getAllKeys());
    for (const key of keys) {
      if (typeof key === 'string' && key.startsWith(`${this.namespace}:`)) {
        names.add({ name: key.slice(this.namespace.length + 1), storage: 'indexeddb' });
      }
    }
    const removed = [];
    for (const entry of names) {
      if (keep.has(entry.name)) continue;
      await this._deleteRawBlob(entry.name, entry.storage);
      removed.push(entry.name);
    }
    return removed;
  }

  async loadCurrent(identity, { verify = true } = {}) {
    const meta = await this._readMeta();
    const order = [meta.pointer.current, meta.pointer.previous].filter(Boolean);
    if (order.length === 0) return { status: 'empty' };
    const identityText = canonicalIdentity(identity);
    let lastError = null;
    for (let index = 0; index < order.length; index += 1) {
      const id = order[index];
      const generation = meta.generations[id];
      if (!generation) {
        lastError = new CheckpointError('corrupt', 'checkpoint generation metadata is missing');
        continue;
      }
      if (canonicalIdentity(generation.identity) !== identityText) {
        let workspaceBytes = null;
        try {
          workspaceBytes = await this._verifyStoredBlob(generation.workspace);
        } catch {}
        return {
          status: 'incompatible',
          generationId: id,
          meta: generation,
          workspaceBytes,
        };
      }
      try {
        const stateBytes = verify ? await this._verifyStoredBlob(generation.state) : await this._readRawBlob(generation.state.name, generation.state.storage);
        const workspaceBytes = verify ? await this._verifyStoredBlob(generation.workspace) : await this._readRawBlob(generation.workspace.name, generation.workspace.storage);
        return {
          status: index === 0 ? 'ok' : 'recovered',
          generationId: id,
          corruptGenerationId: index > 0 ? order[0] : null,
          meta: generation,
          stateBytes,
          workspaceBytes,
        };
      } catch (error) {
        lastError = error;
      }
    }
    return {
      status: 'corrupt',
      error: lastError?.message ?? 'checkpoint is corrupt',
    };
  }

  async promoteRecovered(generationId) {
    const meta = await this._readMeta();
    if (!meta.generations?.[generationId]) {
      throw new CheckpointError('invalid', 'recovered checkpoint generation is missing');
    }
    const corrupt = meta.pointer.current === generationId ? null : meta.pointer.current;
    const next = {
      ...meta,
      pointer: { current: generationId, previous: corrupt },
      updatedAt: Date.now(),
    };
    await this._writeMeta(next);
    return generationId;
  }

  async listGenerations() {
    const meta = await this._readMeta();
    const current = meta.pointer.current;
    const previous = meta.pointer.previous;
    return Object.values(meta.generations)
      .filter(Boolean)
      .map((generation) => ({
        id: generation.id,
        createdAt: generation.createdAt ?? null,
        current: generation.id === current,
        previous: generation.id === previous,
        stateBytes: generation.state?.bytes ?? null,
        workspaceBytes: generation.workspace?.bytes ?? null,
        stateSha256: generation.state?.sha256 ?? null,
        workspaceSha256: generation.workspace?.sha256 ?? null,
      }))
      .sort((left, right) => (right.createdAt ?? 0) - (left.createdAt ?? 0));
  }

  async describe() {
    const meta = await this._readMeta();
    return {
      namespace: this.namespace,
      storage: this._blobMode,
      pointer: meta.pointer ?? { current: null, previous: null },
      generations: await this.listGenerations(),
    };
  }

  async reset() {
    const meta = await this._readMeta();
    const names = new Set();
    for (const generation of Object.values(meta.generations)) {
      if (generation?.state?.name) names.add(generation.state.name);
      if (generation?.workspace?.name) names.add(generation.workspace.name);
    }
    if (this._opfsDir) {
      try {
        for await (const [name, handle] of this._opfsDir.entries()) {
          if (handle.kind === 'file') names.add(name);
        }
      } catch {}
    }
    for (const name of names) {
      await this._deleteRawBlob(name, this._blobMode);
      await this._deleteRawBlob(name, this._blobMode === 'opfs' ? 'indexeddb' : 'opfs').catch(() => {});
    }
    const transaction = this._db.transaction(['namespaces', 'blobs'], 'readwrite');
    transaction.objectStore('namespaces').delete(this.namespace);
    const blobStore = transaction.objectStore('blobs');
    for (const name of names) {
      try { blobStore.delete(this._blobKey(name)); } catch {}
    }
    await transactionDone(transaction);
  }
}

export { encoder as checkpointEncoder };
