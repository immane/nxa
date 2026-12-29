// Run with: node --test crates/nxa-server/tests/web_*.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';

const source = readFileSync(new URL('../web/app.js', import.meta.url), 'utf8');
const token = 'a'.repeat(64);

function fixture({ config = { providers: [], models: [] }, restart = '' } = {}) {
  const timers = new Map();
  const calls = [];
  let nextTimer = 0;
  const noop = () => {};
  const state = {
    connected: false, connecting: false, credential: '', freeConsent: false,
    freeUnavailable: new Set(), config: null, choices: [], selection: null,
    projects: null, projectChoices: [], projectSelection: null, savedView: null,
    session: null, sessionProvider: null, sessionModel: null, connectGeneration: 0,
    healthWatching: false, savedSessions: [], savedPersistence: false,
  };
  const dom = {
    connectionDetail: { textContent: '' }, connect: { disabled: false },
    token: { value: '' }, serverVersion: { textContent: '' },
    model: {
      value: '', replaceChildren() {}, append() {},
    },
    settings: { open: false },
    providerForm: { hidden: true },
    openSettings: { click() { this.clicks = (this.clicks || 0) + 1; dom.settings.open = true; } },
  };
  const context = vm.createContext({
    state, dom, AbortController,
    setTimeout(callback, ms) {
      const id = ++nextTimer;
      timers.set(id, { callback, ms });
      return id;
    },
    clearTimeout(id) { timers.delete(id); },
    TOKEN_PATTERN: /^[a-f\d]{64}$/i,
    anyRunningSession: () => false,
    saveCredential: () => true,
    readSavedCredential: () => '',
    setConnectionStatus: noop, setRunStatus: noop, updateControls: noop,
    updateModelDisplay: noop, populateProjects: noop, renderSidebarTree: noop,
    renderConfigEditors: noop, updateSessionDisplay: noop, updateConnectionDetail: noop,
    startConnectionWatch: noop, stopConnectionWatch: noop, clearServerDown: noop,
    resumeIfNeeded: async () => {},
    refreshSavedSessions: async () => restart,
    savedSessionToOpen: value => value || '',
    openSavedSession: async id => { calls.push(`open:${id}`); },
    currentSavedView: () => true,
    selectSettingsSection(id) { calls.push(`section:${id}`); },
    resetProviderForm({ open = false } = {}) {
      calls.push('reset-provider');
      dom.providerForm.hidden = !open;
      return true;
    },
    node: (tag, className, text) => ({ tag, className, text, value: '' }),
    api: async path => {
      if (path === '/health') return { status: 'ok' };
      if (path === '/config') return config;
      if (path === '/projects') return { enabled: false, mode: 'none', projects: [] };
      throw new Error(`unexpected request: ${path}`);
    },
  });
  vm.runInContext(source.slice(source.indexOf('class ApiError '), source.indexOf('async function api(')), context);
  vm.runInContext(source.slice(source.indexOf('function freeChoice('), source.indexOf('function buildProjectChoices(')), context);
  vm.runInContext(source.slice(source.indexOf('function populateModels('), source.indexOf('/* Saved connection */')), context);
  vm.runInContext(source.slice(source.indexOf('async function connect('), source.indexOf('function disconnect(')), context);
  return {
    state, dom, calls,
    connect: candidate => vm.runInContext(`connect(${JSON.stringify(candidate)})`, context),
    tick() {
      for (const [id, { callback }] of [...timers]) {
        timers.delete(id);
        callback();
      }
    },
    settled: () => new Promise(resolve => setImmediate(resolve)),
  };
}

test('initial authenticated connection without a selectable model opens Provider setup', async () => {
  const f = fixture();
  assert.equal(await f.connect(token), true);
  assert.equal(f.state.connected, true);
  assert.equal(f.state.selection.provider, '@free');
  assert.equal(f.state.selection.label, 'Free (Auto)');
  assert.equal(f.dom.settings.open, true);
  assert.equal(f.dom.openSettings.clicks, 1);
  assert.equal(f.dom.providerForm.hidden, false);
  assert.deepEqual(f.calls, ['section:providers-block', 'reset-provider']);
});

test('configured models skip Provider setup; disabled-only or empty providers guide to it', async () => {
  const configured = fixture({
    config: {
      providers: [{ id: 'local', enabled: true }],
      models: [{ id: 'fast', provider: 'local', name: 'Fast' }],
    },
  });
  await configured.connect(token);
  assert.equal(configured.state.selection.model, 'fast');
  assert.equal(configured.dom.settings.open, false);
  assert.equal(configured.dom.openSettings.clicks, undefined);

  for (const config of [
    { providers: [{ id: 'local', enabled: false }], models: [{ id: 'fast', provider: 'local' }] },
    { providers: [{ id: 'local', enabled: true }], models: [] },
  ]) {
    const f = fixture({ config });
    await f.connect(token);
    assert.equal(f.state.selection.provider, '@free');
    assert.equal(f.dom.settings.open, true);
    assert.equal(f.dom.providerForm.hidden, true);
    assert.deepEqual(f.calls, ['section:providers-block']);
  }
});

test('unauthenticated connections and saved-session restores do not open Provider setup', async () => {
  const anon = fixture();
  await anon.connect('');
  assert.equal(anon.state.connected, true);
  assert.equal(anon.dom.settings.open, false);
  assert.deepEqual(anon.calls, []);
  anon.dom.settings.open = true;
  await anon.connect(token);
  assert.deepEqual(anon.calls, ['section:providers-block', 'reset-provider']);
  assert.equal(anon.dom.openSettings.clicks, undefined);

  const restoring = fixture({ restart: 'saved' });
  await restoring.connect(token);
  assert.equal(restoring.dom.settings.open, false);
  assert.equal(restoring.dom.providerForm.hidden, true);
  restoring.tick();
  await restoring.settled();
  assert.deepEqual(restoring.calls, ['open:saved']);
});

test('only the first authenticated success offers setup; reconnects do not reopen and consent resets', async () => {
  const f = fixture();
  await f.connect(token);
  assert.deepEqual(f.calls, ['section:providers-block', 'reset-provider']);
  f.dom.settings.open = false;
  f.state.freeConsent = true;
  f.calls.length = 0;
  f.dom.openSettings.clicks = 0;

  await f.connect('b'.repeat(64));
  assert.equal(f.state.freeConsent, false, 'consent is not carried over');
  assert.equal(f.dom.settings.open, false);
  assert.equal(f.dom.openSettings.clicks, 0);
  assert.deepEqual(f.calls, []);

  f.state.connected = false;
  f.state.credential = '';
  f.dom.settings.open = false;
  f.calls.length = 0;
  await f.connect(token);
  assert.equal(f.dom.settings.open, false);
  assert.equal(f.dom.openSettings.clicks, 0);
  assert.deepEqual(f.calls, []);
});
