// Run with: node --test crates/nxa-server/tests/web_*.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';
import { label, t } from '../web/i18n.mjs';

const source = readFileSync(new URL('../web/app.js', import.meta.url), 'utf8');
const taskSectionStart = source.indexOf('/* Session task views */');
const taskSectionEnd = source.indexOf('/* End session task views */');
assert.ok(taskSectionStart >= 0 && taskSectionEnd > taskSectionStart, 'session task views section exists');
const taskSection = source.slice(taskSectionStart, taskSectionEnd);

function control(id) {
  return {
    id,
    textContent: '',
    hidden: false,
    disabled: false,
    open: false,
    value: '',
    scrollTop: 0,
    children: [],
    attributes: {},
    onclick: null,
    onchange: null,
    onclose: null,
    setAttribute(name, value) { this.attributes[name] = String(value); },
    getAttribute(name) { return this.attributes[name] ?? null; },
    replaceChildren(...children) { this.children = children; },
    showModal() { this.open = true; },
    close() {
      if (!this.open) return;
      this.open = false;
      this.onclose?.();
    },
  };
}

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((done, fail) => { resolve = done; reject = fail; });
  return { promise, resolve, reject };
}

function fixture({ api: handler = async () => ({ tasks: [] }) } = {}) {
  const timers = new Map();
  let nextTimer = 0;
  const calls = [];
  const state = {
    connected: true,
    taskViews: true,
    session: 'session',
    connectGeneration: 1,
    active: false,
    taskView: null,
  };
  const dom = {
    taskCount: control('task-count'),
    taskDialog: control('task-dialog'),
    taskSelect: control('task-select'),
    taskStream: control('task-stream'),
    taskOutput: control('task-output'),
    taskNext: control('task-next'),
    taskStop: control('task-stop'),
    taskRange: control('task-range'),
    taskRefresh: control('task-refresh'),
    taskError: control('task-error'),
  };
  dom.taskStream.value = 'stdout';
  const byId = new Map(Object.values(dom).map(element => [element.id, element]));
  const document = {
    hidden: false,
    querySelector(selector) {
      assert.ok(selector.startsWith('#'), `unexpected selector ${selector}`);
      return byId.get(selector.slice(1)) ?? null;
    },
  };
  const context = vm.createContext({
    state,
    document,
    t,
    label,
    AbortController,
    node: (tag, className = '', text = '') => ({
      tag, className, textContent: text, value: '', children: [],
    }),
    setTimeout(callback, ms) {
      const id = ++nextTimer;
      timers.set(id, { callback, ms });
      return id;
    },
    clearTimeout(id) { timers.delete(id); },
    api(path, options) {
      const call = {
        path,
        method: options?.method || 'GET',
        body: options?.body,
        signal: options?.signal,
      };
      calls.push(call);
      try {
        return Promise.resolve(handler(path, options, call));
      } catch (error) {
        return Promise.reject(error);
      }
    },
  });
  vm.runInContext(taskSection, context);
  const delaySort = (left, right) => left[1].ms - right[1].ms || left[0] - right[0];
  return {
    state,
    dom,
    document,
    calls,
    run: code => vm.runInContext(code, context),
    settled: () => new Promise(resolve => setImmediate(resolve)),
    delays: () => [...timers.values()].map(timer => timer.ms).sort((a, b) => a - b),
    tickNext() {
      const next = [...timers.entries()].sort(delaySort)[0];
      assert.ok(next, 'expected a pending timer');
      timers.delete(next[0]);
      next[1].callback();
      return next[1].ms;
    },
  };
}

test('task polling starts only for a visible connected task-view session', async () => {
  const f = fixture({ api: async () => ({ tasks: [] }) });
  f.state.connected = false;
  f.run('syncTaskView()');
  await f.settled();
  assert.equal(f.calls.length, 0);

  f.state.connected = true;
  f.state.taskViews = false;
  f.run('syncTaskView()');
  await f.settled();
  assert.equal(f.calls.length, 0);

  f.state.taskViews = true;
  f.state.session = null;
  f.run('syncTaskView()');
  await f.settled();
  assert.equal(f.calls.length, 0);

  f.state.session = 'alpha';
  f.document.hidden = true;
  f.run('syncTaskView()');
  await f.settled();
  assert.equal(f.calls.length, 0);

  f.document.hidden = false;
  f.run('syncTaskView()');
  await f.settled();
  assert.deepEqual(f.calls.map(call => call.path), ['/sessions/alpha/tasks']);
  assert.deepEqual(f.delays(), [15000]);

  f.document.hidden = true;
  f.run('syncTaskView()');
  assert.deepEqual(f.delays(), [], 'hiding the page cancels the pending refresh');
  f.document.hidden = false;
  f.run('syncTaskView()');
  await f.settled();
  assert.equal(f.calls.length, 2);

  f.state.connected = false;
  f.run('syncTaskView()');
  assert.equal(f.state.taskView, null);
  assert.equal(f.dom.taskCount.hidden, true);
  assert.deepEqual(f.delays(), [], 'disconnecting clears the task view timer');
});

test('stale session, connection generation, and output responses are discarded', async () => {
  const pending = [];
  const f = fixture({
    api: (path, options) => {
      const request = deferred();
      pending.push({ path, options, ...request });
      return request.promise;
    },
  });
  f.state.session = 'one';
  f.run('syncTaskView()');
  assert.deepEqual(f.calls.map(call => call.path), ['/sessions/one/tasks']);
  assert.equal(f.calls[0].method, 'GET');
  assert.ok(f.calls[0].signal instanceof AbortSignal);
  const first = pending.shift();

  f.state.session = 'two';
  f.run('syncTaskView()');
  assert.equal(first.options.signal.aborted, true, 'switching sessions aborts the old list');
  assert.equal(f.calls.at(-1).path, '/sessions/two/tasks');
  const second = pending.shift();

  f.state.connectGeneration += 1;
  f.run('syncTaskView()');
  assert.equal(second.options.signal.aborted, true, 'reconnecting aborts the old list');
  assert.equal(f.calls.at(-1).path, '/sessions/two/tasks');
  assert.equal(f.calls.length, 3);
  const third = pending.shift();

  first.resolve({ tasks: [{ task_id: 'old', run: 'r', call: 'c', status: 'running' }] });
  second.resolve({ tasks: [{ task_id: 'stale', run: 'r', call: 'c', status: 'running' }] });
  await f.settled();
  assert.equal(f.dom.taskSelect.children.length, 0);
  assert.equal(f.dom.taskCount.hidden, true);
  assert.equal(f.dom.taskCount.textContent, '');

  third.resolve({ tasks: [{ task_id: 't1', run: 'r', call: 'c', status: 'running' }] });
  await f.settled();
  assert.deepEqual(f.dom.taskSelect.children.map(option => option.value), ['t1']);
  assert.equal(f.dom.taskCount.hidden, false);
  assert.equal(f.dom.taskCount.textContent, 'Tasks · 1');

  f.run('openTasks()');
  assert.equal(f.dom.taskDialog.open, true);
  const list = pending.shift();
  assert.equal(list.path, '/sessions/two/tasks');
  list.resolve({ tasks: [{ task_id: 't1', run: 'r', call: 'c', status: 'running' }] });
  await f.settled();
  const page = pending.shift();
  assert.equal(page.path, '/sessions/two/tasks/t1/output?stream=stdout&offset=0');
  assert.equal(f.dom.taskOutput.textContent, 'Loading…');

  f.state.session = 'three';
  f.run('syncTaskView()');
  assert.equal(f.dom.taskDialog.open, false);
  assert.equal(page.options.signal.aborted, true);
  assert.equal(f.dom.taskSelect.children.length, 0);
  assert.equal(f.dom.taskOutput.textContent, '');
  assert.equal(f.dom.taskRange.textContent, '');
  assert.equal(f.dom.taskCount.hidden, true);
  const next = pending.shift();
  assert.equal(next.path, '/sessions/three/tasks');

  page.resolve({ offset: 0, next: 1, end: 1, text: 'late output', discarded: 0, truncated: false });
  await f.settled();
  assert.equal(f.dom.taskOutput.textContent, '', 'a stale page must not write into the new session view');

  next.resolve({ tasks: [] });
  await f.settled();
  assert.equal(f.dom.taskSelect.children.length, 0);
});

test('slow clients keep one task-list request in flight', async () => {
  const pending = [];
  const f = fixture({
    api: (path, options) => {
      const request = deferred();
      pending.push({ path, options, ...request });
      return request.promise;
    },
  });
  f.run('syncTaskView()');
  f.run('syncTaskView()');
  f.run('syncTaskView()');
  assert.equal(f.calls.length, 1);
  assert.deepEqual(f.delays(), [10000], 'only the request timeout is pending');
  const first = pending.shift();
  first.resolve({ tasks: [{ task_id: 't1', run: 'r', call: 'c', status: 'running' }] });
  await f.settled();
  assert.equal(f.calls.length, 1);
  assert.deepEqual(f.delays(), [2500]);

  assert.equal(f.tickNext(), 2500);
  assert.equal(f.calls.length, 2);
  assert.deepEqual(f.delays(), [10000]);
  const second = pending.shift();
  f.run('syncTaskView()');
  f.run('syncTaskView()');
  assert.equal(f.calls.length, 2, 'overlapping syncs cannot start another list request');
  assert.equal(f.dom.taskSelect.children[0].value, 't1');

  second.resolve({ tasks: [{ task_id: 't1', run: 'r', call: 'c', status: 'done', exit_code: 0 }] });
  await f.settled();
  assert.equal(f.calls.length, 2);
  assert.deepEqual(f.delays(), [2500]);
  assert.match(f.dom.taskSelect.children[0].textContent, /Exit 0/);
});

test('an old server without task endpoints stops polling and reports unavailability', async () => {
  for (const status of [403, 404, 409]) {
    const f = fixture({
      api: async () => { throw Object.assign(new Error(`HTTP ${status}`), { status }); },
    });
    f.state.session = 'legacy';
    f.run('syncTaskView()');
    await f.settled();
    assert.equal(f.calls.length, 1, `status ${status}`);
    assert.deepEqual(f.calls.map(call => call.path), ['/sessions/legacy/tasks']);
    assert.equal(f.dom.taskError.textContent, 'Tasks unavailable in this session.');
    assert.equal(f.dom.taskCount.hidden, true);
    assert.equal(f.dom.taskSelect.children.length, 0);
    assert.equal(f.dom.taskStop.disabled, true);
    assert.equal(f.dom.taskRefresh.disabled, true);
    assert.equal(f.dom.taskNext.disabled, true);
    assert.deepEqual(f.delays(), [], `status ${status} schedules no polling retry`);

    f.run('syncTaskView()');
    await f.settled();
    assert.equal(f.calls.length, 1, `status ${status} remains unavailable`);
  }
});

test('task output renders untrusted text literally with bounded paging and stream selection', async () => {
  const outputRequests = [];
  const f = fixture({
    api: async path => {
      if (path === '/sessions/session/tasks') {
        return { tasks: [{ task_id: 't1', run: 'r', call: 'c', status: 'running' }] };
      }
      if (path.startsWith('/sessions/session/tasks/t1/output?')) {
        outputRequests.push(path);
        const url = new URL(path, 'http://localhost');
        const stream = url.searchParams.get('stream');
        const offset = Number(url.searchParams.get('offset'));
        if (stream === 'stderr') return { offset: 0, next: 3, end: 3, text: 'err', discarded: 0, truncated: false };
        if (offset === 0) {
          return { offset: 0, next: 4, end: 8, text: '<script>alert(1)</script>\n', discarded: 2, truncated: true };
        }
        return { offset: 4, next: 8, end: 8, text: '<b>done</b>', discarded: 0, truncated: false };
      }
      throw new Error(`unexpected request ${path}`);
    },
  });
  f.run('syncTaskView()');
  await f.settled();
  assert.equal(f.dom.taskSelect.value, 't1');
  assert.equal(f.dom.taskCount.hidden, false);
  assert.equal(f.dom.taskCount.textContent, 'Tasks · 1');
  assert.match(f.dom.taskSelect.children[0].textContent, /t1 · Running · r \/ c/);
  assert.equal(f.dom.taskStop.disabled, false);

  f.run('openTasks()');
  await f.settled();
  assert.equal(f.dom.taskDialog.open, true);
  assert.equal(f.dom.taskStream.value, 'stdout');
  assert.equal(f.dom.taskOutput.textContent, '<script>alert(1)</script>\n');
  assert.equal(f.dom.taskOutput.scrollTop, 0);
  assert.equal(f.dom.taskRange.textContent, 'Bytes 0–4 / 8 · 2 bytes discarded');
  assert.equal(f.dom.taskNext.disabled, false);
  assert.equal(f.dom.taskRefresh.disabled, false);

  await f.dom.taskNext.onclick();
  assert.equal(f.dom.taskOutput.textContent, '<b>done</b>');
  assert.equal(f.dom.taskRange.textContent, 'Bytes 4–8 / 8');
  assert.equal(f.dom.taskNext.disabled, true);
  assert.deepEqual(outputRequests, [
    '/sessions/session/tasks/t1/output?stream=stdout&offset=0',
    '/sessions/session/tasks/t1/output?stream=stdout&offset=4',
  ]);

  f.dom.taskStream.value = 'stderr';
  await f.dom.taskStream.onchange();
  assert.equal(f.dom.taskOutput.textContent, 'err');
  assert.equal(f.dom.taskRange.textContent, 'Bytes 0–3 / 3');
  assert.equal(f.dom.taskNext.disabled, true);
  assert.equal(outputRequests[2], '/sessions/session/tasks/t1/output?stream=stderr&offset=0');
});

test('stopping a running task posts an empty body once and refreshes status', async () => {
  let releaseStop;
  const stops = [];
  const f = fixture({
    api: async (path, options) => {
      if (path === '/sessions/session/tasks') {
        return { tasks: [{ task_id: 't1', run: 'r', call: 'c', status: 'running' }] };
      }
      if (path === '/sessions/session/tasks/t1/stop') {
        stops.push({ method: options?.method, body: options?.body });
        await new Promise(resolve => { releaseStop = resolve; });
        return {};
      }
      if (path.startsWith('/sessions/session/tasks/t1/output?')) {
        return { offset: 0, next: 0, end: 0, text: '', discarded: 0, truncated: false };
      }
      throw new Error(`unexpected request ${path}`);
    },
  });
  f.run('syncTaskView()');
  await f.settled();
  assert.equal(f.dom.taskStop.disabled, false);
  const stopping = f.dom.taskStop.onclick();
  assert.equal(f.dom.taskStop.disabled, true);
  f.dom.taskStop.onclick();
  assert.equal(stops.length, 1);
  assert.equal(stops[0].method, 'POST');
  assert.deepEqual({ ...stops[0].body }, {});
  releaseStop({});
  await stopping;
  await f.settled();
  assert.equal(f.dom.taskStop.disabled, false);
  assert.equal(f.dom.taskError.textContent, '');
  assert.equal(f.calls.filter(call => call.path === '/sessions/session/tasks').length, 2);
});
