import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';
import { label, t } from '../web/i18n.mjs';

const source = readFileSync(new URL('../web/app.js', import.meta.url), 'utf8');

test('Free discovers only after consent and never replaces a configured choice', async () => {
  const calls = [];
  const state = { session: 's', sessionProvider: '@free', sessionModel: 'free/Vireonix/auto' };
  const context = vm.createContext({
    state, ApiError: Error, updateModelDisplay() {},
    api: async (path, options) => {
      calls.push([path, JSON.stringify(options.body)]);
      return { models: ['free/OVHcloud/Qwen3.6-27B', 'free/Vireonix/auto'] };
    },
  });
  vm.runInContext(source.slice(source.indexOf('function freeChoice('), source.indexOf('function buildProjectChoices(')), context);
  vm.runInContext(source.slice(source.indexOf('async function resolveFreeChoice('), source.indexOf('/* Sending */')), context);
  assert.equal(context.buildChoices({ models: [{ id: 'm', provider: 'p' }] })[0].provider, 'p');
  state.selection = context.buildChoices({})[0];
  assert.equal(state.selection.label, 'Free (Auto)');
  await assert.rejects(context.ensureSession());
  assert.equal(calls.length, 0);
  state.freeConsent = true;
  await context.ensureSession();
  assert.deepEqual(calls, [['/config/model-catalog', '{"preset":"@free"}']]);
  assert.equal(state.selection.model, state.sessionModel);
  assert.ok(!('demo' in state.selection));
  state.savedPersistence = true;
  state.freeUnavailable = new Set([state.sessionModel]);
  await assert.rejects(context.ensureSession());
  assert.equal(calls.length, 2);
  assert.equal(state.sessionModel, 'free/Vireonix/auto');
  assert.equal(calls[1][0], '/config/model-catalog');
});

test('declining Free keeps the draft and sends nothing', async () => {
  const f = fixture();
  f.state.credential = 'local';
  f.state.selection = { provider: '@free', model: null };
  f.run("globalThis.window = { confirm: () => false }; globalThis.t = text => text;");
  f.run(source.slice(source.indexOf('function confirmFree('), source.indexOf('async function resolveFreeChoice(')));
  await f.run('sendMessage()');
  assert.equal(f.state.freeConsent, false);
  assert.equal(f.dom.message.value, 'second task');
  assert.equal(f.submitted.length, 0);
});

function fixture({ allowNotices = false } = {}) {
  const functions = source.slice(source.indexOf('async function refreshPromptInbox('), source.indexOf('function appendUserMessage('));
  const submitted = [];
  const rendered = [];
  const messages = [];
  const children = [];
  const pendingRows = [];
  const marks = [];
  const notices = [];
  const calls = [];
  let sideGate = null;
  let sideReply = { answer: 'An aside.', usage: {} };
  const state = { session: 'session', run: 'first', active: true, connected: true };
  const dom = {
    message: { value: 'second task' },
    promptInbox: { before(row) { pendingRows.push(row); } },
    sideQuestion: {
      open: false, dataset: {},
      showModal() { this.open = true; },
      close() { this.open = false; },
    },
    sideQuestionAnswer: { textContent: '' },
    sideQuestionUsage: { textContent: '' },
    sideQuestionText: { textContent: '' },
    sideQuestionLoading: { hidden: true },
    sideQuestionCopy: { disabled: true, setAttribute() {}, getAttribute() { return null; } },
  };
  const inbox = {
    items: [{ id: 'draft', input: 'second task' }],
    recent: [{ id: 'first-id', input: 'first task', run: 'first' }],
  };
  const context = vm.createContext({
    state, dom, t, label,
    document: { hidden: false },
    crypto: { randomUUID: () => 'draft' },
    api: async (path, options) => {
      calls.push({ path, options });
      if (options?.method === 'POST') {
        submitted.push(options.body);
        if (path.endsWith('/side-question')) {
          if (sideGate) await sideGate.promise;
          return typeof sideReply === 'function' ? sideReply() : sideReply;
        }
        if (options.body.delivery === 'steer') return { reply: 'steering', id: 'draft' };
        return { reply: 'queued', id: 'draft' };
      }
      return inbox;
    },
    renderPromptInbox: input => rendered.push(input),
    node: (_, __, text = '') => ({
      textContent: text, children: [], setAttribute() {},
      append(...children) { this.children.push(...children); },
      remove() { this.removed = true; },
    }),
    renderChildCompletion: item => children.push(item),
    appendUserMessage: text => messages.push(text),
    markSessionActivity: id => marks.push(id),
    renderSidebarTree() {},
    ensureSession: async () => {},
    savedSessionCanSend: () => true,
    attachStream: async () => {},
    stopStream() {}, resetRunState() {}, setSessionTitleFromInput() {},
    updateControls() {}, setRunStatus() {}, updateSessionDisplay() {},
    addNotice(kind, text, key) {
      if (!allowNotices) assert.fail('unexpected notice');
      notices.push({ kind, text, key });
    },
    setTimeout,
    renderMarkdown: (element, answer) => { element.textContent = answer; },
  });
  vm.runInContext(functions, context);
  return {
    state, dom, inbox, submitted, rendered, messages, children, pendingRows, marks, notices, calls,
    run: code => vm.runInContext(code, context),
    holdSideQuestion() {
      let resolve;
      const promise = new Promise(done => { resolve = done; });
      sideGate = { promise, resolve };
    },
    releaseSideQuestion(reply = { answer: 'An aside.', usage: {} }) {
      sideReply = reply;
      const gate = sideGate;
      sideGate = null;
      gate?.resolve();
    },
  };
}

test('sending while active queues without displaying the waiting prompt as a user turn', async () => {
  const f = fixture();
  const sending = f.run('sendMessage()');
  const [row] = f.pendingRows;
  assert.equal(row.children[0].children[1].textContent, 'Queueing…');
  assert.deepEqual(f.messages, []);
  assert.equal(f.dom.message.value, '');
  await sending;
  assert.equal(f.submitted.length, 1);
  assert.equal(f.submitted[0].delivery, 'queue');
  assert.equal(f.submitted[0].submission_id, 'draft');
  assert.equal(f.dom.message.value, '');
  assert.equal(f.state.run, 'first');
  assert.equal(f.rendered[0].items[0].input, 'second task');
  assert.equal(row.removed, true);
  assert.deepEqual(f.messages, []);
  assert.deepEqual(f.marks, [], 'queueing waits for the run to start before reordering');
});

test('the next accepted inbox run is adopted once without submitting it again', async () => {
  const f = fixture();
  f.state.active = false;
  f.inbox.recent.push({ id: 'draft', input: 'second task', run: 'second' });
  f.inbox.items = [];
  await f.run('refreshPromptInbox(state.session, { adopt: true })');
  await f.run('refreshPromptInbox(state.session, { adopt: true })');
  assert.equal(f.state.run, 'second');
  assert.equal(f.state.active, true);
  assert.deepEqual(f.messages, ['second task']);
  assert.equal(f.submitted.length, 0);
  assert.deepEqual(f.marks, ['session'], 'an adopted run becomes the latest task start');
});

test('an adopted child follow-up is displayed without a fabricated user turn', async () => {
  const f = fixture();
  f.state.active = false;
  f.inbox.recent.push({
    id: 'child-item', kind: 'child-completion', parent_run: 'first',
    run: 'child-run', job_id: 'job-1', status: 'completed',
  });
  f.inbox.items = [];
  await f.run('refreshPromptInbox(state.session, { adopt: true })');
  assert.equal(f.state.run, 'child-run');
  assert.equal(f.state.active, true);
  assert.deepEqual(f.messages, []);
  assert.equal(f.children.length, 1);
  assert.equal(f.children[0].job_id, 'job-1');
  assert.deepEqual(f.marks, ['session']);
});

test('/btw opens a separate answer without queueing or adding a user turn', async () => {
  const f = fixture();
  f.dom.message.value = '/btw why?';
  await f.run('sendMessage()');
  assert.equal(f.submitted.length, 1);
  assert.equal(f.submitted[0].question, 'why?');
  assert.equal(f.submitted[0].delivery, undefined);
  assert.equal(f.dom.sideQuestion.open, true);
  assert.equal(f.dom.sideQuestionAnswer.textContent, 'An aside.');
  assert.equal(f.dom.sideQuestionUsage.textContent, 'Usage not reported');
  assert.equal(f.dom.sideQuestionText.textContent, 'why?');
  assert.equal(f.dom.sideQuestion.dataset.state, 'done');
  assert.equal(f.dom.sideQuestionLoading.hidden, true);
  assert.equal(f.dom.sideQuestionCopy.disabled, false);
  assert.equal(f.state.run, 'first');
  assert.deepEqual(f.messages, []);
});

test('/btw without a session explains why it cannot ask and keeps the draft', async () => {
  const f = fixture({ allowNotices: true });
  f.state.session = null;
  f.dom.message.value = '/btw why?';
  await f.run('sendMessage()');
  assert.deepEqual(f.notices, [{
    kind: 'warning', text: 'Start a conversation before using /btw.', key: 'side-question-input',
  }]);
  assert.equal(f.dom.message.value, '/btw why?');
  assert.equal(f.dom.sideQuestion.open, false);
  assert.equal(f.submitted.length, 0);
  assert.equal(f.calls.length, 0);
});

test('/btw keeps the draft when dismissed before completion and reopens one request', async () => {
  const f = fixture();
  f.dom.message.value = '/btw why?';
  f.holdSideQuestion();
  const sending = f.run('sendMessage()');
  assert.equal(f.submitted.length, 1);
  assert.equal(f.dom.sideQuestion.open, true);
  assert.equal(f.dom.sideQuestion.dataset.state, 'loading');

  f.dom.sideQuestion.close();
  await f.run('sendMessage()');
  assert.equal(f.submitted.length, 1, 'repeating the pending /btw only reopens the dialog');
  assert.equal(f.dom.sideQuestion.open, true);
  assert.equal(f.dom.message.value, '/btw why?');

  f.dom.sideQuestion.close();
  f.releaseSideQuestion({ answer: 'An aside.', usage: {} });
  await sending;
  assert.equal(f.dom.sideQuestion.dataset.state, 'done');
  assert.equal(f.dom.sideQuestionAnswer.textContent, 'An aside.');
  assert.equal(f.dom.message.value, '/btw why?', 'completion while dismissed keeps the draft');

  await f.run('sendMessage()');
  assert.equal(f.submitted.length, 1, 'repeating the same /btw reuses the answer without another request');
  assert.equal(f.calls.length, 1);
  assert.equal(f.dom.sideQuestion.open, true);
  assert.equal(f.dom.sideQuestionAnswer.textContent, 'An aside.');
});

test('the explicit Steer action targets the current run without adding a premature user turn', async () => {
  const f = fixture();
  await f.run('sendMessage({ steer: true })');
  assert.equal(f.submitted[0].delivery, 'steer');
  assert.equal(f.submitted[0].run, 'first');
  assert.equal(f.dom.message.value, '');
  assert.deepEqual(f.messages, []);
});

test('submissions leave Helper edit authority to the server default', async () => {
  const f = fixture();
  await f.run('sendMessage({ steer: true })');
  assert.equal(f.submitted[0].allow_helper_edits, undefined);
  f.dom.message.value = 'edit task';
  await f.run('sendMessage()');
  assert.equal(f.submitted[1].allow_helper_edits, undefined);
  f.state.readOnlyNextTask = true;
  f.dom.message.value = 'read only';
  await f.run('sendMessage()');
  assert.equal(f.submitted[2].allow_helper_edits, undefined);
  assert.equal(f.submitted[2].mode, 'read_only');
});

test('the composer exposes no Helper edit option', () => {
  const html = readFileSync(new URL('../web/index.html', import.meta.url), 'utf8');
  assert.doesNotMatch(html, /allow-helper-edits|tools-mode-helper|Allow helpers to edit files/);
  assert.doesNotMatch(source, /allowHelperEdits|sessionWritableHelpers|allow-helper-edits/);
});

function toolsModeFixture() {
  const control = (textContent = '') => ({
    textContent, attributes: {}, handlers: {},
    replaceChildren(_, label) { this.textContent = label; },
    append() {},
    setAttribute(name, value) { this.attributes[name] = value; },
    removeAttribute(name) { delete this.attributes[name]; },
    addEventListener(type, handler) { this.handlers[type] = handler; },
    focus() { document.activeElement = this; },
  });
  const dom = {
    toolsMode: control(), toolsModeAuto: control(), toolsModeReadOnly: control('Read only'),
    toolsModeAnnouncement: {}, toolsModeMenu: control(), message: control(),
  };
  const state = {
    connected: true, teamwork: true, projects: { mode: 'development', enabled: true },
    session: 'example', sessionExecution: { backend: 'local', permission_mode: 'development' },
    sessionProjectId: 'project',
    selection: { provider: 'p', model: 'm' }, sessionProvider: 'p', sessionModel: 'm',
  };
  const document = { createTextNode: text => text, activeElement: null };
  const context = vm.createContext({
    dom, state, document, icon() {}, node() {}, ICONS: {},
    hidePopoverIfOpen(panel) { panel.open = false; },
    popoverIsOpen: panel => panel.open,
    positionPopover() {},
  });
  vm.runInContext(source.slice(source.indexOf('function teamworkEligibility('), source.indexOf('function renderHelperStatus(')), context);
  vm.runInContext(source.slice(source.indexOf('dom.toolsModeAuto.addEventListener('), source.indexOf('dom.menuModel.addEventListener(')), context);
  const update = () => vm.runInContext('updateToolsModeChip()', context);
  update();
  return { state, dom, document, update };
}

test('container sessions offer Build and Plan for the next task', () => {
  const { state, dom, update } = toolsModeFixture();
  state.projects = { mode: 'container', enabled: false };
  state.session = null;
  update();
  assert.equal(dom.toolsMode.hidden, false);
  assert.equal(dom.toolsMode.disabled, false);
  assert.equal(dom.toolsMode.textContent, 'Build');
  assert.equal(dom.toolsModeAuto.textContent, 'Build');
  assert.equal(dom.toolsModeReadOnly.textContent, 'Plan');
  dom.toolsModeReadOnly.handlers.click();
  assert.equal(state.readOnlyNextTask, true);
  assert.equal(dom.toolsMode.textContent, 'Plan');
  assert.equal(dom.toolsModeAnnouncement.textContent, 'Plan for the next task.');
  dom.toolsModeAuto.handlers.click();
  assert.equal(state.readOnlyNextTask, false);
  assert.equal(dom.toolsMode.textContent, 'Build');
});

test('tool mode stays open with only next-task modes', () => {
  const { dom, document } = toolsModeFixture();
  assert.equal('allowHelperEdits' in dom, false);
  dom.toolsModeMenu.open = true;
  dom.toolsModeMenu.handlers.toggle({ newState: 'open' });
  assert.equal(document.activeElement, dom.toolsModeAuto);
  assert.equal(dom.toolsMode.textContent, 'Auto in project');
  assert.equal(dom.toolsModeAuto.attributes['aria-pressed'], 'true');
  dom.toolsModeReadOnly.handlers.click();
  assert.equal(dom.toolsModeMenu.open, true);
  assert.equal(dom.toolsMode.textContent, 'Read only');
  assert.equal(dom.toolsModeReadOnly.attributes['aria-pressed'], 'true');
  assert.equal(dom.toolsModeAnnouncement.textContent, 'Read only for the next task.');
  dom.toolsModeAuto.handlers.click();
  assert.equal(dom.toolsMode.textContent, 'Auto in project');
  dom.toolsModeMenu.handlers.keydown({ key: 'Escape', preventDefault() {} });
  assert.equal(dom.toolsModeMenu.open, false);
  assert.equal(document.activeElement, dom.toolsMode);
});

test('mobile permission sheet keeps the full mode name and closes after selection', () => {
  const { state, dom, update } = toolsModeFixture();
  state.mobile = true;
  update();
  assert.equal(dom.toolsMode.textContent, 'Auto');
  assert.equal(dom.toolsMode.attributes['aria-label'], 'Auto in project');
  dom.toolsModeMenu.open = true;
  dom.toolsModeReadOnly.handlers.click();
  assert.equal(dom.toolsModeMenu.open, false);
  assert.equal(dom.toolsMode.attributes['aria-label'], 'Read only');
  state.mobile = false;
  update();
  assert.equal(state.readOnlyNextTask, true);
  assert.equal(dom.toolsMode.textContent, 'Read only');
});

test('Windows Beta can switch task modes', () => {
  const { state, dom, update } = toolsModeFixture();
  state.projects.mode = 'windows-beta';
  state.sessionExecution = { backend: 'local', permission_mode: 'strict' };
  state.projects.automatic_creation = true;
  state.projects.automatic_commands = true;
  update();
  assert.equal(dom.toolsMode.disabled, false);
  assert.match(dom.toolsModeAuto.title, /new files run automatically.*PowerShell commands run automatically through MXC/);
  dom.toolsModeReadOnly.handlers.click();
  assert.equal(state.readOnlyNextTask, true);
  assert.match(dom.toolsMode.title, /commands are blocked/);
  assert.equal(dom.toolsModeAnnouncement.textContent, 'Read only for the next task.');
  dom.toolsModeAuto.handlers.click();
  assert.equal(state.readOnlyNextTask, false);
  state.projects.automatic_creation = state.projects.automatic_commands = false;
  update();
  assert.equal(dom.toolsModeAuto.textContent, 'Ask first · Windows Beta');
  assert.match(dom.toolsModeAuto.title, /PowerShell commands require approval/);
});

test('disabled workspace mode reports no workspace access without project tools', () => {
  const { state, dom, update } = toolsModeFixture();
  state.projects = { mode: 'none', enabled: false };
  state.sessionExecution = { backend: 'none', permission_mode: null };
  update();
  assert.equal(dom.toolsMode.hidden, false);
  assert.equal(dom.toolsMode.disabled, true);
  assert.equal(dom.toolsMode.textContent, 'Tools disabled');
  assert.equal(dom.toolsMode.title, 'No workspace access.');
  assert.match(source, /none: \['Tools disabled', 'No workspace access\.'\]/);
});

test('child completion renders as a helper card through the safe Markdown path', () => {
  const functions = source.slice(source.indexOf('function renderChildCompletion('), source.indexOf('function renderHistory('))
    + source.slice(source.indexOf('const DELEGATE_ROLES'), source.indexOf('function finishDelegateTool('));
  const rendered = [];
  const markdown = [];
  const state = { delegateJobs: new Map([['job-1', { role: 'explore', task: 'find the parser', state: 'running' }]]) };
  const context = vm.createContext({
    state,
    node(tag, css, text) {
      return { tag, css, text, dataset: {}, children: [], append(...children) { this.children.push(...children); } };
    },
    appendNode: element => rendered.push(element),
    renderMarkdown: (element, text) => markdown.push(text),
    renderHelperStatus() {},
    formatCompactTokens: value => `${value}`,
  });
  vm.runInContext(functions, context);
  vm.runInContext(`renderChildCompletion({job_id: 'job-1', status: 'completed', text: '<script>data</script>', input_tokens: 12, output_tokens: 3})`, context);
  assert.equal(rendered.length, 1);
  assert.equal(rendered[0].tag, 'details');
  assert.equal(rendered[0].dataset.status, 'completed');
  const summary = rendered[0].children[0];
  assert.equal(summary.children[1].text, 'Explore · find the parser');
  assert.equal(summary.children[2].text, 'Completed');
  assert.deepEqual(markdown, ['<script>data</script>']);
  assert.equal(state.delegateJobs.get('job-1').state, 'completed');
  assert.match(rendered[0].children[1].children[1].text, /Helper usage 12 in · 3 out/);
  vm.runInContext(`renderChildCompletion({job_id: 'job-1', status: 'completed', text: 'again'})`, context);
  assert.equal(rendered.length, 1, 'a job result renders once');
});

test('/btw failures show an error state and keep the draft for another try', async () => {
  const f = fixture();
  f.dom.message.value = '/btw why?';
  f.run("api = async () => { throw new Error('provider unavailable'); }");
  await f.run('sendMessage()');
  assert.equal(f.dom.sideQuestion.open, true);
  assert.equal(f.dom.sideQuestion.dataset.state, 'error');
  assert.equal(f.dom.sideQuestionAnswer.textContent, 'Could not answer: provider unavailable');
  assert.equal(f.dom.sideQuestionLoading.hidden, true);
  assert.equal(f.dom.sideQuestionCopy.disabled, true);
  assert.equal(f.dom.message.value, '/btw why?');
});
