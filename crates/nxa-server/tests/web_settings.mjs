// Run with: node --test crates/nxa-server/tests/web_*.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';
import { installLocalePicker, label, t } from '../web/i18n.mjs';

test('project settings display reported tool networking without guessing old-server defaults', () => {
  const source = readFileSync(new URL('../web/app.js', import.meta.url), 'utf8');
  const state = { projects: { enabled: true, mode: 'development', projects: [] } };
  const dom = Object.fromEntries(['projectName', 'projectPath', 'addProject', 'chooseProjectFolder', 'projectsNote', 'projectStatus']
    .map(key => [key, {}]));
  dom.projectList = {
    children: [],
    replaceChildren() { this.children = []; },
    append(child) { this.children.push(child); },
  };
  dom.projectForm = { setAttribute() {} };
  const context = vm.createContext({
    state, dom,
    node: (tag, _class, text) => ({ tag, text }),
  });
  vm.runInContext(source.slice(source.indexOf('function configModeLabel('), source.indexOf('function renderProviderList(')), context);
  for (const [value, label] of [[undefined, 'not reported'], [true, 'enabled (host reachability)'], [false, 'disabled']]) {
    state.projects.network_access = value;
    vm.runInContext('renderProjectsList()', context);
    assert.ok(dom.projectsNote.textContent.includes(`tool network ${label}`));
  }
  state.connected = true;
  state.projects = { enabled: true, mode: 'windows-read-only', projects: [], network_access: null };
  vm.runInContext('renderProjectsList()', context);
  assert.match(dom.projectsNote.textContent, /Windows read\/list only.*command execution is unavailable/);
  assert.equal(dom.addProject.disabled, true);
  assert.equal(dom.chooseProjectFolder.disabled, true);
  for (const [access, label] of [[true, 'public egress and host loopback'], [false, 'disabled (including loopback)']]) {
    state.projects = { enabled: true, mode: 'windows-beta', projects: [], network_access: access, automatic_creation: true };
    vm.runInContext('renderProjectsList()', context);
    assert.match(dom.projectsNote.textContent, /Windows Beta \(MXC\).*Commands require approval.*hard links/);
    assert.match(dom.projectsNote.textContent, /create new files automatically in the project/);
    assert.ok(dom.projectsNote.textContent.includes(`tool network ${label}`));
    assert.equal(dom.addProject.disabled, true);
    assert.equal(dom.chooseProjectFolder.disabled, true);
  }
  state.projects.automatic_commands = true;
  vm.runInContext('renderProjectsList()', context);
  assert.match(dom.projectsNote.textContent, /PowerShell commands run automatically through MXC/);
  delete state.projects.automatic_creation;
  delete state.projects.automatic_commands;
  vm.runInContext('renderProjectsList()', context);
  assert.match(dom.projectsNote.textContent, /Creating files requires approval/);
  assert.match(dom.projectsNote.textContent, /Commands require approval/);
  state.projects = { enabled: false, mode: 'container', network_access: false };
  vm.runInContext('renderProjectsList()', context);
  assert.match(dom.projectsNote.textContent, /Disposable session container.*tool network disabled.*No extra project mounts/);
  state.projects = {
    enabled: false, mode: 'container', network_access: true, allocation: 'shared',
    mounts: [{ name: 'api', writable: true }, { name: 'docs', writable: false }],
  };
  vm.runInContext('renderProjectsList()', context);
  assert.match(dom.projectsNote.textContent, /Managed Shared allocation.*tool network enabled/);
  assert.match(dom.projectsNote.textContent, /api \(rw\), docs \(ro\)/);
  state.projects = { enabled: false, mode: 'none' };
  vm.runInContext('renderProjectsList()', context);
  assert.match(dom.projectsNote.textContent, /Real tools are not enabled/);
  assert.equal(context.configModeLabel('none'), 'Tools disabled');
  assert.equal(context.configModeLabel('fakes'), 'Unknown tool mode');
  assert.deepEqual(dom.projectList.children, []);
  state.projects.desktop_project_picker = true;
  vm.runInContext('renderProjectsList()', context);
  assert.match(dom.projectsNote.textContent, /Local tools are off/);
  assert.deepEqual(dom.projectList.children, [
    { tag: 'a', text: 'Open Project…', href: 'nxa://open-project' },
  ]);
  assert.doesNotMatch(source, /fakes/);
});

test('unrestricted projects render native access without Web enablement or development fallback', () => {
  const source = readFileSync(new URL('../web/app.js', import.meta.url), 'utf8');
  const elements = {};
  const field = id => elements[id] ??= {
    options: [{}, {}], dataset: {}, children: [],
    setAttribute(name, value) { this[name] = value; },
    removeAttribute(name) { delete this[name]; },
    replaceChildren() { this.children = []; },
    append(child) { this.children.push(child); },
    querySelectorAll() { return []; },
  };
  const executionForm = { dataset: {}, elements: { namedItem: field } };
  const state = {
    connected: true, embedded: true, connectGeneration: 1,
    projects: { enabled: true, mode: 'unrestricted', network_access: true, projects: [] },
  };
  const dom = Object.fromEntries(['projectName', 'projectPath', 'addProject', 'chooseProjectFolder', 'projectsNote', 'projectStatus']
    .map(key => [key, {}]));
  dom.projectList = {
    children: [],
    replaceChildren() { this.children = []; },
    append(child) { this.children.push(child); },
  };
  dom.projectForm = { setAttribute() {} };
  dom.executionForm = executionForm;
  const context = vm.createContext({
    state, dom,
    document: { querySelector: selector => field(selector.slice(1)) },
    URLSearchParams, t,
    node: (tag, _class, text) => ({ tag, text }),
  });
  vm.runInContext(source.slice(source.indexOf('function configModeLabel('), source.indexOf('function renderProviderList(')), context);

  assert.equal(context.configModeLabel('unrestricted'), 'Unrestricted tools');
  assert.equal(context.configModeLabel('development'), 'Development tools');
  assert.equal(context.configModeLabel('strict'), 'Strict tools');
  assert.equal(context.configModeLabel('container'), 'Container tools');
  assert.equal(context.configModeLabel('none'), 'Tools disabled');
  vm.runInContext('renderProjectsList()', context);
  assert.match(dom.projectsNote.textContent,
    /^Unrestricted tools · no project jail, sandbox, environment filtering, tool approvals, or tool network restriction/);
  assert.doesNotMatch(dom.projectsNote.textContent, /Unknown tool mode|selected root for project\/temp tools/);

  state.projects = { enabled: true, mode: 'development', network_access: true, projects: [] };
  context.hydrateExecutionForm();
  assert.equal(executionForm.hidden, false);
  assert.match(field('execution-apply').href, /^nxa:\/\/execution\?/);
  field('execution-policy').value = 'strict';
  state.projects = { enabled: true, mode: 'unrestricted', network_access: true, projects: [] };
  context.hydrateExecutionForm();
  assert.equal(executionForm.hidden, true);
  assert.equal(field('execution-apply').hidden, true);
  assert.equal(field('execution-apply').href, undefined);
  assert.equal(executionForm.oninput, null);
  assert.equal(field('execution-policy').value, 'strict');
  const executionSource = source.slice(source.indexOf('function executionOptions('), source.indexOf('function renderProviderList('));
  assert.doesNotMatch(executionSource, /unrestricted/);

  const chipControl = (textContent = '') => ({
    textContent, handlers: {},
    replaceChildren(_, label) { this.textContent = label; },
    append() {},
    setAttribute(name, value) { this[name] = value; },
  });
  const chipDom = {
    toolsMode: chipControl(), toolsModeAuto: chipControl(), toolsModeReadOnly: chipControl('Read only'),
    toolsModeAnnouncement: {}, toolsModeMenu: {},
  };
  const chipContext = vm.createContext({
    state: { connected: true, projects: { enabled: true, mode: 'unrestricted' } },
    dom: chipDom,
    document: { createTextNode: text => text },
    icon() {}, node() {}, ICONS: {}, hidePopoverIfOpen() {},
  });
  vm.runInContext(source.slice(source.indexOf('function sessionToolsMode('), source.indexOf('function chooseToolsMode(')), chipContext);
  vm.runInContext('updateToolsModeChip()', chipContext);
  assert.equal(chipContext.canChooseToolsMode(), false);
  assert.equal(chipDom.toolsMode.hidden, false);
  assert.equal(chipDom.toolsMode.disabled, true);
  assert.equal(chipDom.toolsMode.textContent, 'Unrestricted');
  assert.match(chipDom.toolsMode.title, /no project jail, sandbox, environment filtering, or tool approvals/);
  chipContext.state.session = 'active';
  chipContext.state.sessionExecution = { backend: 'local', permission_mode: 'strict' };
  chipContext.updateToolsModeChip();
  assert.equal(chipDom.toolsMode.textContent, 'Ask first');
  chipContext.state.sessionExecution = null;
  chipContext.state.readOnlyNextTask = true;
  chipContext.updateToolsModeChip();
  assert.equal(chipContext.state.readOnlyNextTask, true);
  assert.equal(chipContext.sessionToolsMode(), 'unknown');
  assert.equal(chipContext.canChooseToolsMode(), false);
  assert.equal(chipDom.toolsMode.hidden, false);
  assert.equal(chipDom.toolsMode.disabled, true);
  assert.equal(chipDom.toolsMode.textContent, 'Mode unknown');
  assert.match(chipDom.toolsMode.title, /could not be verified/);
  chipContext.state.sessionExecution = { backend: 'container', permission_mode: 'unrestricted' };
  chipContext.updateToolsModeChip();
  assert.equal(chipContext.sessionToolsMode(), 'unknown');
  assert.equal(chipDom.toolsMode.hidden, false);
  assert.equal(chipDom.toolsMode.disabled, true);
  assert.equal(chipDom.toolsMode.textContent, 'Mode unknown');
});

test('snapshot recovery updates session execution only for the current view', async () => {
  const source = readFileSync(new URL('../web/app.js', import.meta.url), 'utf8');
  let resolveSnapshot;
  let chipUpdates = 0;
  const requests = [];
  const state = {
    connected: true, session: 's1', run: 'r1', sessionViewGeneration: 1,
    sessionExecution: null, projects: { enabled: true, mode: 'development' },
  };
  class ApiError extends Error {}
  const context = vm.createContext({
    state,
    ApiError,
    api: path => {
      requests.push(path);
      return new Promise(resolve => { resolveSnapshot = resolve; });
    },
    updateToolsModeChip() { chipUpdates++; },
  });
  vm.runInContext(source.slice(source.indexOf('async function fetchSnapshot('),
    source.indexOf('async function resumeIfNeeded(')), context);

  const first = context.fetchSnapshot('s1', 'r1');
  assert.deepEqual(requests, ['/sessions/s1/snapshot?run=r1']);
  resolveSnapshot({ lifecycle: 'active', execution: { backend: 'local', permission_mode: 'unrestricted' } });
  await first;
  assert.deepEqual(state.sessionExecution, { backend: 'local', permission_mode: 'unrestricted' });
  assert.equal(chipUpdates, 1);

  const cleared = context.fetchSnapshot('s1', 'r1');
  resolveSnapshot({ lifecycle: 'active', execution: null });
  await cleared;
  assert.equal(state.sessionExecution, null);
  assert.equal(chipUpdates, 2);

  state.sessionExecution = { backend: 'local', permission_mode: 'strict' };
  const missing = context.fetchSnapshot('s1', 'r1');
  resolveSnapshot({ lifecycle: 'active' });
  await missing;
  assert.deepEqual(state.sessionExecution, { backend: 'local', permission_mode: 'strict' });
  assert.equal(chipUpdates, 2);

  const staleSession = context.fetchSnapshot('s1', 'r1');
  state.session = 's2';
  resolveSnapshot({ lifecycle: 'active', execution: { backend: 'local', permission_mode: 'unrestricted' } });
  await staleSession;
  assert.deepEqual(state.sessionExecution, { backend: 'local', permission_mode: 'strict' });
  assert.equal(chipUpdates, 2);

  state.session = 's1';
  state.sessionViewGeneration = 2;
  const staleGeneration = context.fetchSnapshot('s1', 'r1');
  state.sessionViewGeneration = 3;
  resolveSnapshot({ lifecycle: 'active', execution: null });
  await staleGeneration;
  assert.deepEqual(state.sessionExecution, { backend: 'local', permission_mode: 'strict' });
  assert.equal(chipUpdates, 2);
});

test('container settings list the server startup configuration', () => {
  const source = readFileSync(new URL('../web/app.js', import.meta.url), 'utf8');
  let rows = [];
  const state = {
    projects: {
      mode: 'container', enabled: false, network_access: false, allocation: 'shared',
      mounts: [{ name: 'api', writable: true }, { name: 'docs', writable: false }],
      images: { gateway: 'sha256:g', workload: 'sha256:w' },
    },
  };
  const dom = {
    containerBlock: { hidden: true },
    containerNote: {},
    containerSettings: {
      replaceChildren() { rows = []; },
      append(item) { rows.push(item); },
    },
  };
  const node = (tag, cls, text) => ({
    tag, cls, text, children: [],
    append(child) { this.children.push(child); },
  });
  const context = vm.createContext({ state, dom, node, t });
  vm.runInContext(source.slice(
    source.indexOf('function renderContainerSettings('),
    source.indexOf('function renderProviderList('),
  ), context);
  const render = () => vm.runInContext('renderContainerSettings()', context);
  render();
  const values = Object.fromEntries(rows.map(row => {
    const [title, meta] = row.children[0].children;
    return [title.text, meta.text];
  }));
  assert.equal(values.Execution, 'Container · selected at server startup');
  assert.match(values.Allocation, /Managed Shared/);
  assert.equal(values['Tool network'], 'Disabled');
  assert.equal(values['Gateway image'], 'sha256:g');
  assert.equal(values['Workload image'], 'sha256:w');
  assert.equal(values['Project mounts'], 'api (rw), docs (ro)');
  assert.match(dom.containerNote.textContent, /startup configuration/);

  state.projects.allocation = null;
  state.projects.mounts = [];
  vm.runInContext('renderContainerSettings()', context);
  assert.match(rows[1].children[0].children[1].text, /Disposable/);
  assert.equal(rows[5].children[0].children[1].text, 'Primary workspace only');

  state.projects = { mode: 'development' };
  vm.runInContext('renderContainerSettings()', context);
  assert.match(dom.containerNote.textContent, /Connect/);
  const options = context.executionOptions;
  assert.equal(options('container', 'enabled', 'tag', 'tag'), null);
  assert.equal(options('local', '--tools', '', ''), null);
  assert.equal(options('local', 'disabled', 'tag', 'tag').join(' '), '--execution local --network disabled');
  const digest = `sha256:${'a'.repeat(64)}`;
  assert.equal(options('container', 'enabled', digest, digest).length, 8);
  assert.deepEqual(rows, []);
});

test('execution settings switch from local to container without dispatching invalid options', () => {
  const source = readFileSync(new URL('../web/app.js', import.meta.url), 'utf8');
  const elements = {};
  const field = id => elements[id] ??= {
    options: [{}, {}], setAttribute(name, value) { this[name] = value; },
    removeAttribute(name) { delete this[name]; },
  };
  const mounts = field('execution-mounts');
  mounts.replaceChildren = () => { mounts.rows = []; };
  mounts.append = row => mounts.rows.push(row);
  mounts.querySelectorAll = () => mounts.rows.map(row => row.children[0]);
  const executionForm = { dataset: {}, elements: { namedItem: field } };
  const state = { connected: true, embedded: true, projects: { mode: 'development', enabled: true, network_access: false, projects: [{id: 'project-3', name: 'Docs'}] } };
  const context = vm.createContext({
    state, dom: { executionForm }, document: { querySelector: selector => field(selector.slice(1)) },
    URLSearchParams, t, node: () => ({ dataset: {}, children: [], append(child) { this.children.push(child); } }),
  });
  vm.runInContext(source.slice(source.indexOf('function executionOptions('), source.indexOf('function renderProviderList(')), context);
  for (const id of ['gateway', 'workload']) field(`execution-${id}`).value = '';
  context.hydrateExecutionForm();
  assert.equal(executionForm.hidden, false);
  assert.equal(field('execution-mode').value, 'local');
  const apply = field('execution-apply');
  assert.match(new URL(apply.href).searchParams.get('args'), /;--permission-mode;development$/);
  field('execution-policy').value = 'unrestricted';
  executionForm.onchange();
  assert.equal(apply.href, undefined);
  field('execution-policy').value = 'strict';
  executionForm.onchange();
  assert.match(new URL(apply.href).searchParams.get('args'), /;--strict-tools$/);
  field('execution-mode').value = 'container';
  executionForm.oninput();
  assert.equal(apply.href, undefined);
  const digest = `sha256:${'a'.repeat(64)}`;
  field('execution-gateway').value = field('execution-workload').value = digest;
  executionForm.oninput();
  assert.equal(new URL(apply.href).searchParams.get('args'),
    `--execution;container;--network;disabled;--gateway-image;${digest};--container-image;${digest};NXA_CONTAINER_ALLOCATION=dedicated;NXA_CONTAINER_LIMITS=2:4:256`);
  field('execution-cpus').value = 0;
  executionForm.oninput();
  assert.equal(apply.href, undefined);
  field('execution-cpus').value = 4;
  field('execution-allocation').value = 'shared';
  executionForm.onchange();
  assert.equal(apply.href, undefined);
  mounts.querySelectorAll()[0].value = 'ro';
  field('execution-workload').value = `registry.example:5000/nxa@${digest}`;
  executionForm.oninput();
  assert.match(new URL(apply.href).searchParams.get('args'), /LIMITS=4:4:256;NXA_CONTAINER_MOUNTS=project-3:ro$/);
  state.parkedSessions = new Map([['other', { activity: 'active' }]]);
  let blocked = false;
  apply.onclick({ preventDefault() { blocked = true; } });
  assert.equal(blocked, true);
  state.embedded = false;
  context.hydrateExecutionForm();
  assert.equal(apply.hidden, true);
  assert.match(field('execution-cli').value, /^--execution container --network disabled/);
});

test('about panel presents the app logo, title, and version together', () => {
  const html = readFileSync(new URL('../web/index.html', import.meta.url), 'utf8');
  const about = html.slice(html.indexOf('id="about-panel"'));
  assert.match(about, /<img class="about-logo" src="\/assets\/icon-192\.png"/);
  const header = about.slice(about.indexOf('class="about-header"'), about.indexOf('class="install-block"'));
  assert.ok(header.indexOf('id="about-title"') < header.indexOf('id="server-version"'));
});

test('appearance separates language from text and layout, and theme contains background before palette', () => {
  const html = readFileSync(new URL('../web/index.html', import.meta.url), 'utf8');
  const sections = [...html.matchAll(/data-settings-section="([^"]+)"/g)].map((match) => match[1]);
  assert.deepEqual(sections.slice(0, 3), ['appearance-panel', 'theme-panel', 'connection-form']);
  const appearanceStart = html.indexOf('id="appearance-panel"');
  const themeStart = html.indexOf('id="theme-panel"');
  assert.ok(appearanceStart > -1 && themeStart > appearanceStart);
  const appearance = html.slice(appearanceStart, themeStart);
  const languageStart = appearance.indexOf('id="language-settings"');
  const layoutStart = appearance.indexOf('id="interface-settings"');
  assert.ok(languageStart > -1 && layoutStart > languageStart);
  assert.match(
    appearance.slice(languageStart),
    /id="ui-language"[\s\S]*<\/section>\s*<section class="interface-settings"/,
  );
  assert.ok(!appearance.slice(layoutStart).includes('ui-language'));
  assert.ok(!appearance.includes('id="theme"'));
  assert.ok(!appearance.includes('id="background-picker"'));
  const theme = html.slice(themeStart, html.indexOf('id="connection-form"'));
  const backgroundStart = theme.indexOf('id="background-picker"');
  const paletteStart = theme.indexOf('id="theme"');
  assert.ok(backgroundStart > -1 && paletteStart > backgroundStart);
});

test('settings categories select one panel, retain form drafts and reset scrolling', () => {
  const html = readFileSync(new URL('../web/index.html', import.meta.url), 'utf8');
  const source = readFileSync(new URL('../web/app.js', import.meta.url), 'utf8');
  const ids = [...html.matchAll(/data-settings-section="([^"]+)"/g)].map((match) => match[1]);
  assert.ok(ids.includes('plugins-block'));
  assert.equal(new Set(ids).size, ids.length);
  const dom = {
    settingsButtons: ids.map((id) => ({
      dataset: { settingsSection: id },
      attributes: {},
      setAttribute(key, value) { this.attributes[key] = value; },
      removeAttribute(key) { delete this.attributes[key]; },
    })),
    settingsPanels: ids.map((id) => {
      assert.ok(html.includes(`id="${id}"`));
      assert.ok(html.includes(`aria-controls="${id}"`));
      return { id, hidden: id !== 'appearance-panel', draft: 'unsaved form value' };
    }),
    settingsContent: { scrollTop: 200 },
  };
  const context = vm.createContext({ dom });
  vm.runInContext(source.slice(source.indexOf('function selectSettingsSection('), source.indexOf('/* Wiring */')), context);
  for (const id of ids) {
    dom.settingsContent.scrollTop = 200;
    vm.runInContext(`selectSettingsSection(${JSON.stringify(id)})`, context);
    assert.deepEqual(dom.settingsPanels.filter((panel) => !panel.hidden).map((panel) => panel.id), [id]);
    assert.deepEqual(dom.settingsButtons.filter((button) => button.attributes['aria-current'] === 'page')
      .map((button) => button.dataset.settingsSection), [id]);
    assert.equal(dom.settingsContent.scrollTop, 0);
    assert.ok(dom.settingsPanels.every((panel) => panel.draft === 'unsaved form value'));
  }
  vm.runInContext(`selectSettingsSection('unknown')`, context);
  assert.equal(dom.settingsPanels.find((panel) => !panel.hidden).id, ids.at(-1));
});

test('missing plugin settings elements do not abort module wiring', () => {
  const source = readFileSync(new URL('../web/app.js', import.meta.url), 'utf8');
  const context = vm.createContext({ document: { querySelector: () => null } });
  assert.doesNotThrow(() => vm.runInContext(
    source.slice(source.indexOf('const pluginFile ='), source.indexOf('dom.openSettings.addEventListener')),
    context,
  ));
});

test('plugin settings import manifest data and enable only on explicit action', async () => {
  const source = readFileSync(new URL('../web/app.js', import.meta.url), 'utf8');
  const element = (text = '') => ({
    textContent: text, children: [], listeners: {},
    setAttribute(name, value) { this[name] = value; },
    addEventListener(kind, handler) { this.listeners[kind] = handler; },
    append(...children) { this.children.push(...children); },
    replaceChildren() { this.children = []; },
  });
  const parts = Object.fromEntries(['file', 'status', 'items'].map(id => [`#plugin-${id}`, element()]));
  const calls = [];
  let directoryGrant = null;
  const manifest = { id: 'fixture', version: 2, tools: [
    { name: 'one', description: '<b>literal</b>', exec: { argv: ['/bin/cat'], input: 'json-stdin' },
      input_schema: { type: 'object' } },
  ] };
  const context = vm.createContext({
    document: { querySelector: id => parts[id] },
    node: (_, __, text) => element(text),
    api: async (path, { body }) => {
      calls.push({ path, action: body?.action });
      if (body?.action === 'set-read-directory') directoryGrant = body.directory;
      return { read_directory_supported: true,
        items: [{ manifest, enabled: body?.action === 'enable', read_directory: directoryGrant }] };
    },
  });
  vm.runInContext(source.slice(source.indexOf('const pluginFile ='), source.indexOf('dom.openSettings.addEventListener')), context);
  context.file = manifest;
  await vm.runInContext(`loadPlugins(async () => ({ action: 'import', manifest: file }))`, context);
  const [row] = parts['#plugin-items'].children;
  assert.match(row.children[0].textContent, /Disabled/);
  assert.equal(row.children[1].textContent, 'one: <b>literal</b>');
  assert.match(row.children[2].textContent, /json-stdin/);
  assert.match(row.children[3].textContent, /"type": "object"/);
  assert.deepEqual(calls, [{ path: '/plugins', action: 'import' }]);
  const input = row.children.find(child => child['aria-label'] === 'External read-only directory');
  input.value = '/Applications/Google Chrome.app';
  row.children.find(child => child.textContent === 'Save read-only directory').listeners.click();
  assert.equal(directoryGrant, '/Applications/Google Chrome.app');
  await new Promise(resolve => setImmediate(resolve));
  const reviewed = parts['#plugin-items'].children[0];
  assert(reviewed.children.some(child => child.textContent === directoryGrant));
  reviewed.children.find(child => child.textContent === 'Enable').listeners.click();
  assert.deepEqual(calls.at(-1), { path: '/plugins', action: 'enable' });
});

function thinkingFixture(config = {}) {
  const source = readFileSync(new URL('../web/app.js', import.meta.url), 'utf8');
  const html = readFileSync(new URL('../web/index.html', import.meta.url), 'utf8');
  const dom = Object.fromEntries([...source.slice(0, source.indexOf('const state =')).matchAll(/(\w+): document.querySelector\(/g)]
    .map(([, key]) => [key, {
      value: '', dataset: {}, options: [], disabled: false, textContent: '', listeners: {}, children: [],
      validity: { badInput: false },
      addEventListener(type, listener) { this.listeners[type] = listener; },
      setAttribute(name, value) { this[name] = value; },
      getAttribute(name) { return this[name]; },
      focus() { this.focused = true; },
      append(...children) { this.children.push(...children); },
      replaceChildren() { this.children = []; },
      querySelector() { return null; },
      querySelectorAll() { return []; },
    }]));
  const sections = [...html.matchAll(/data-settings-section="([^"]+)"/g)].map(([, id]) => id);
  dom.settingsPanels = sections.map((id) => ({ id, hidden: id !== 'appearance-panel' }));
  dom.settingsButtons = sections.map((id) => ({
    dataset: { settingsSection: id }, setAttribute() {}, removeAttribute() {},
  }));
  dom.settingsContent = { scrollTop: 0 };
  dom.settings.open = true;
  const state = {
    connected: true, credential: 'test-token', thinkingSaving: false, approvals: new Map(),
    config: {
      providers: [{ id: 'local', display_name: 'Local', adapter: 'direct', protocol: 'chat_completions',
        endpoint: 'http://localhost:11434/v1', credential: { env: 'LOCAL_KEY' }, default_model: 'qwen' }],
      models: [{ id: 'fast', provider: 'local', name: 'qwen' }],
      ...config,
    },
  };
  const requests = [];
  let failure = null;
  let release;
  let wait = null;
  let discard = true;
  const timers = new Map();
  let nextTimer = 0;
  const context = vm.createContext({
    dom, state, URL, label, t,
    setTimeout(fn) { const id = ++nextTimer; timers.set(id, fn); return id; },
    clearTimeout(id) { timers.delete(id); },
    node: (_tag, _class, textContent) => ({ textContent, setAttribute(name, value) { this[name] = value; } }),
    confirm: () => discard,
    fetch: async (path, options) => {
      const body = options.body === undefined ? undefined : JSON.parse(options.body);
      requests.push({ path, ...options, body });
      if (wait) await wait;
      if (failure) return { ok: false, status: failure.status, json: async () => ({ error: failure.message }) };
      if (path === '/config/model-catalog') {
        const models = body.provider === 'deepseek'
          ? ['deepseek-v4.1-flash'] : ['qwen', 'deepseek-v4.1-flash', 'vendor/next:v2'];
        return { ok: true, json: async () => ({ models }) };
      }
      const summary = JSON.parse(JSON.stringify(state.config));
      if (options.method === 'DELETE') {
        const id = decodeURIComponent(path.split('/').at(-1));
        const collection = path.startsWith('/config/models/') ? 'models' : 'providers';
        summary[collection] = summary[collection].filter((entry) => entry.id !== id);
      } else if (path === '/config/thinking') {
        if (body.task_reasoning_effort === 'inherit') delete summary.task_reasoning_effort;
        else summary.task_reasoning_effort = body.task_reasoning_effort;
      } else if (body.preset) {
        const id = body.preset;
        summary.providers.push({ id, display_name: id, default_model: body.default_model, credential: { stored: id } });
        summary.added_model = body.default_model.replace(/[^a-zA-Z0-9_-]/g, '-');
        summary.models.push({ id: summary.added_model, provider: id, name: body.default_model });
      } else {
        const entries = path === '/config/providers' ? summary.providers : summary.models;
        const entry = { ...body };
        if (entries === summary.models && !entry.id) {
          if (entries.some(model => model.provider === entry.provider && model.name === entry.name)) {
            return { ok: false, status: 409, json: async () => ({ error: 'this API model is already added for the provider' }) };
          }
          entry.id = entry.name.replace(/[^a-zA-Z0-9_-]/g, '-');
          summary.added_model = entry.id;
        }
        delete entry.api_token;
        if (entry.task_reasoning_effort === 'inherit') delete entry.task_reasoning_effort;
        const original = path.startsWith('/config/models/') ? decodeURIComponent(path.split('/').at(-1)) : entry.id;
        if (entries === summary.models && !entry.name) entry.name = entry.id;
        const index = entries.findIndex((item) => item.id === original);
        if (index < 0) entries.push(entry);
        else entries[index] = entry;
      }
      return { ok: true, json: async () => summary };
    },
    setFormStatus(element, message, status) { element.textContent = message; element.dataset.state = status; },
    markUnauthorized() { state.connected = false; },
    renderProjectsList() {}, renderSidebarTree() {}, renderProviderList() {}, renderModelList() {},
    updateProjectDisplay() {}, updateModelDisplay() {}, updateSidebarProjectControls() {},
    updateComposerActivity() {}, updateConnectionDetail() {}, populateModels() {}, updateSessionDisplay() {},
  });
  const run = (code) => vm.runInContext(code, context);
  run(source.slice(source.indexOf('class ApiError '), source.indexOf('function markUnauthorized(')));
  run(source.slice(source.indexOf('function optionalCount('), source.indexOf('function updateConnectionDetail(')));
  run(source.slice(source.indexOf('function updateProjectFormControls('), source.indexOf('function renderProviderList(')));
  run(source.slice(source.indexOf('function catalogPicker('), source.indexOf('function populateModels(')));
  run(source.slice(source.indexOf('function updateControls('), source.indexOf('function resetRunState(')));
  run(source.slice(source.indexOf('function sessionSwitchLocked('), source.indexOf('function updateProjectTreeState(')));
  run(source.slice(source.indexOf('function selectSettingsSection('), source.indexOf('/* Wiring */')));
  run(source.slice(source.indexOf("dom.newProvider.addEventListener('click'"), source.indexOf('/* Composer palette */')));
  run('resetProviderForm(); resetModelForm(); renderConfigEditors({ hydrateThinking: true }); updateControls();');
  return {
    dom, state, requests, run,
    submit: (form) => dom[form].listeners.submit({ preventDefault() {} }),
    fail(status, message) { failure = status === null ? null : { status, message }; },
    pause() { wait = new Promise((resolve) => { release = resolve; }); },
    resume() { release(); },
    allowDiscard(value) { discard = value; },
    flushTimers() {
      const pending = [...timers.values()];
      timers.clear();
      return Promise.all(pending.map(fn => fn()));
    },
  };
}

test('provider presets keep connection fields out of the default flow and load after key entry', async () => {
  const f = thinkingFixture();
  f.dom.newProvider.listeners.click();
  f.run("applyProviderPreset('opencode-go')");
  assert.equal(f.dom.providerCustomFields.hidden, true);
  assert.equal(f.dom.providerManualField.hidden, true);
  assert.equal(f.requests.length, 0);
  f.dom.providerApiToken.value = 'fixture-go-key';
  f.dom.providerApiToken.listeners.input();
  assert.equal(f.requests.length, 0);
  await f.flushTimers();
  assert.equal(f.dom.providerCatalogPicker.hidden, false);
  assert.deepEqual(f.requests[0].body, { preset: 'opencode-go', api_token: 'fixture-go-key' });
  assert.equal(f.state.config.providers.length, 1, 'a lookup must not save anything');
  f.dom.providerModelOptions.value = 'deepseek-v4.1-flash';
  f.dom.providerModelOptions.listeners.change();
  await f.submit('providerForm');
  assert.deepEqual(f.requests[1].body, {
    preset: 'opencode-go', default_model: 'deepseek-v4.1-flash', api_token: 'fixture-go-key',
  });
  assert.equal(f.state.config.models.at(-1).name, 'deepseek-v4.1-flash');
  assert.equal(f.dom.providerApiToken.value, '');
  assert.equal(f.dom.providerForm.hidden, true);
  assert.equal(f.dom.providerList.hidden, false);
});

test('local Ollama loads installed models without a key; custom connection is explicit', async () => {
  const f = thinkingFixture();
  f.run("applyProviderPreset('ollama')");
  assert.equal(f.dom.providerTokenField.hidden, true);
  assert.deepEqual(f.requests[0].body, { preset: 'ollama', api_token: '' });
  f.dom.providerDefaultModel.value = 'qwen';
  await f.submit('providerForm');
  assert.deepEqual(f.requests[1].body, { preset: 'ollama', default_model: 'qwen' });
  assert.equal(f.dom.providerForm.hidden, true);
  f.run("applyProviderPreset('custom')");
  assert.equal(f.dom.providerCustomFields.hidden, false);
  assert.equal(f.dom.providerManualField.hidden, false);
  assert.equal(f.dom.providerCatalog.hidden, true);
});

test('thinking controls hydrate omitted defaults without writes or copying inherited settings', () => {
  for (const effort of [undefined, 'low', 'none']) {
    const fixture = thinkingFixture(effort === undefined ? {} : { task_reasoning_effort: effort });
    const { dom, state, requests, run } = fixture;
    const before = JSON.stringify(state.config);
    assert.equal(dom.taskThinking.value, effort ?? 'inherit');
    run("editProvider('local'); editModel('fast');");
    assert.equal(dom.providerTaskThinking.value, 'inherit');
    assert.equal(dom.modelTaskThinking.value, 'inherit');
    assert.equal(JSON.stringify(state.config), before);
    assert.equal(requests.length, 0);
  }
});

test('provider and model editors preserve explicit thinking and reset new forms to inherit', () => {
  const { dom, state, requests, run } = thinkingFixture({ task_reasoning_effort: 'none' });
  for (const effort of ['low', 'none', undefined]) {
    state.config.providers[0].task_reasoning_effort = effort;
    state.config.models[0].task_reasoning_effort = effort;
    run("editProvider('local'); editModel('fast');");
    assert.equal(dom.providerTaskThinking.value, effort ?? 'inherit');
    assert.equal(dom.modelTaskThinking.value, effort ?? 'inherit');
    dom.newProvider.listeners.click();
    dom.newModel.listeners.click();
    assert.equal(dom.providerTaskThinking.value, 'inherit');
    assert.equal(dom.modelTaskThinking.value, 'inherit');
  }
  assert.equal(requests.filter(request => request.path !== '/config/model-catalog').length, 0);
});

test('global thinking saves low, off and explicit inherit using authenticated API and canonical config', async () => {
  const { dom, state, requests, submit } = thinkingFixture();
  for (const effort of ['low', 'none', 'inherit']) {
    dom.taskThinking.value = effort;
    await submit('thinkingForm');
    const request = requests.at(-1);
    assert.equal(request.path, '/config/thinking');
    assert.equal(request.method, 'POST');
    assert.deepEqual(request.body, { task_reasoning_effort: effort });
    assert.equal(request.headers.Authorization, 'Bearer test-token');
    assert.equal(request.headers['Content-Type'], 'application/json');
    assert.equal(state.config.task_reasoning_effort, effort === 'inherit' ? undefined : effort);
    assert.equal(Object.hasOwn(state.config, 'task_reasoning_effort'), effort !== 'inherit');
    assert.equal(dom.taskThinking.value, effort);
    assert.equal(dom.thinkingStatus.dataset.state, 'ok');
  }
});

test('provider and model thinking overrides save and clear without changing inherited defaults', async () => {
  const { dom, state, requests, submit, run } = thinkingFixture({ task_reasoning_effort: 'low' });
  for (const scope of ['provider', 'model']) {
    const entries = scope === 'provider' ? 'providers' : 'models';
    for (const effort of ['low', 'none', 'inherit']) {
      run(scope === 'provider' ? "editProvider('local')" : "editModel('fast')");
      dom[`${scope}TaskThinking`].value = effort;
      await submit(`${scope}Form`);
      assert.equal(requests.at(-1).path, scope === 'provider' ? '/config/providers' : '/config/models/fast');
      assert.equal(requests.at(-1).body.task_reasoning_effort, effort);
      assert.equal(state.config[entries][0].task_reasoning_effort, effort === 'inherit' ? undefined : effort);
      assert.equal(Object.hasOwn(state.config[entries][0], 'task_reasoning_effort'), effort !== 'inherit');
      assert.equal(state.config.task_reasoning_effort, 'low');
      assert.equal(dom[`${scope}Form`].hidden, true);
      assert.equal(dom[`${scope}List`].hidden, false);
      assert.equal(dom.settingsSaveError.textContent, '');
    }
  }
});

test('editing an API model ID preserves the local ID and deletion requires confirmation', async () => {
  const f = thinkingFixture();
  f.run("editModel('fast')");
  assert.equal(f.dom.deleteModel.hidden, false);
  f.dom.modelId.value = 'renamed';
  f.dom.modelName.value = 'vendor/replacement:v2';
  await f.submit('modelForm');
  assert.equal(f.requests.at(-1).path, '/config/models/fast');
  assert.equal(f.requests.at(-1).body.name, 'vendor/replacement:v2');
  assert.equal(f.requests.at(-1).body.id, 'fast');
  assert.equal(f.state.config.models.length, 1);
  assert.equal(f.state.config.models[0].name, 'vendor/replacement:v2');
  f.run("editModel('fast')");
  f.allowDiscard(false);
  await f.dom.deleteModel.listeners.click();
  assert.equal(f.requests.length, 1);
  f.allowDiscard(true);
  await f.dom.deleteModel.listeners.click();
  assert.equal(f.requests.at(-1).path, '/config/models/fast');
  assert.equal(f.requests.at(-1).method, 'DELETE');
  assert.equal(f.state.config.models.length, 0);
  assert.equal(f.dom.deleteModel.hidden, true);
});

test('unrelated provider and model saves preserve the global thinking draft across panel changes', async () => {
  for (const scope of ['provider', 'model']) {
    const { dom, state, requests, submit, run } = thinkingFixture({ task_reasoning_effort: 'low' });
    run("selectSettingsSection('thinking-form')");
    dom.taskThinking.value = 'none';
    run(`selectSettingsSection('${scope}s-block')`);
    run(scope === 'provider' ? "editProvider('local')" : "editModel('fast')");
    await submit(`${scope}Form`);
    run("selectSettingsSection('thinking-form')");
    assert.equal(dom.settingsPanels.find((panel) => !panel.hidden).id, 'thinking-form');
    assert.equal(dom.taskThinking.value, 'none');
    assert.equal(state.config.task_reasoning_effort, 'low');
    assert.equal(requests.length, 1);
    await submit('thinkingForm');
    assert.equal(requests.at(-1).path, '/config/thinking');
    assert.equal(requests.at(-1).body.task_reasoning_effort, 'none');
    assert.equal(state.config.task_reasoning_effort, 'none');
    assert.equal(dom.taskThinking.value, 'none');
  }
});

test('explicit connection hydration replaces a thinking draft with the loaded setting', () => {
  const { dom, state, requests, run } = thinkingFixture({ task_reasoning_effort: 'low' });
  dom.taskThinking.value = 'none';
  run('renderConfigEditors({ hydrateThinking: true })');
  assert.equal(dom.taskThinking.value, 'low');
  dom.taskThinking.value = 'none';
  delete state.config.task_reasoning_effort;
  run('renderConfigEditors({ hydrateThinking: true })');
  assert.equal(dom.taskThinking.value, 'inherit');
  assert.equal(requests.length, 0);
});

test('thinking save disables controls, prevents duplicate saves and does not write until confirmed', async () => {
  const fixture = thinkingFixture();
  const { dom, state, requests, submit } = fixture;
  fixture.pause();
  dom.taskThinking.value = 'none';
  const before = state.config;
  const saving = submit('thinkingForm');
  assert.equal(dom.saveThinking.disabled, true);
  assert.equal(dom.taskThinking.disabled, true);
  assert.equal(dom.thinkingStatus.dataset.state, 'busy');
  assert.equal(state.config, before);
  await submit('thinkingForm');
  assert.equal(requests.length, 1);
  fixture.resume();
  await saving;
  assert.equal(dom.saveThinking.disabled, false);
  assert.equal(dom.taskThinking.disabled, false);
  assert.equal(state.config.task_reasoning_effort, 'none');
});

test('provider API tokens save only with a stored reference and clear after success', async () => {
  const { dom, state, requests, submit, run } = thinkingFixture();
  run("editProvider('local')");
  dom.providerCredentialKind.value = 'stored';
  dom.providerCredentialKind.listeners.change();
  dom.providerCredentialName.value = 'local';
  dom.providerApiToken.value = 'secret-token';
  await submit('providerForm');
  const request = requests.at(-1);
  assert.equal(request.path, '/config/providers');
  assert.equal(request.body.credential.stored, 'local');
  assert.equal(request.body.api_token, 'secret-token');
  assert.equal(dom.providerApiToken.value, '');
  assert.equal(dom.providerForm.hidden, true);
  assert.equal(Object.hasOwn(state.config.providers[0], 'api_token'), false);
  assert.equal(dom.settingsSaveError.textContent, '');

  run("editProvider('local')");
  dom.providerCredentialKind.value = 'env';
  dom.providerCredentialKind.listeners.change();
  dom.providerCredentialName.value = 'LOCAL_KEY';
  await submit('providerForm');
  assert.equal(Object.hasOwn(requests.at(-1).body, 'api_token'), false);
  assert.equal(dom.providerTokenField.hidden, true);
});

test('editors separate list, create and edit modes and protect unsaved drafts', () => {
  const f = thinkingFixture();
  assert.equal(f.dom.providerForm.hidden, true);
  assert.equal(f.dom.modelForm.hidden, true);
  f.dom.newProvider.listeners.click();
  assert.equal(f.dom.providerForm.hidden, false);
  assert.equal(f.dom.providerEditorMode.textContent, 'NEW PROVIDER');
  assert.equal(f.dom.saveProvider.textContent, 'Create provider');
  f.dom.providerDisplay.value = 'Draft connection';
  f.dom.providerForm.listeners.input({ target: f.dom.providerDisplay });
  f.allowDiscard(false);
  f.run("editProvider('local')");
  assert.equal(f.dom.providerDisplay.value, 'Draft connection');
  f.dom.cancelProvider.listeners.click();
  assert.equal(f.dom.providerForm.hidden, false);
  f.allowDiscard(true);
  f.dom.cancelProvider.listeners.click();
  assert.equal(f.dom.providerForm.hidden, true);
  assert.equal(f.dom.providerForm.dataset.dirty, 'false');
  f.run("editProvider('local')");
  assert.equal(f.dom.providerEditorMode.textContent, 'EDIT PROVIDER');
  assert.equal(f.dom.providerId.readOnly, true);
  assert.equal(f.dom.saveProvider.textContent, 'Save changes');
  f.dom.newModel.listeners.click();
  assert.equal(f.dom.modelForm.hidden, false);
  assert.equal(f.dom.modelAdvanced.open, false);
  f.dom.modelForm.listeners.change({ target: f.dom.modelProvider });
  f.allowDiscard(false);
  f.run("editModel('fast')");
  assert.equal(f.dom.modelEditorMode.textContent, 'NEW MODEL');
  f.allowDiscard(true);
  f.run("editModel('fast')");
  assert.equal(f.dom.modelEditorMode.textContent, 'EDIT MODEL');
});

test('new entries cannot silently replace an existing provider or duplicate a model', async () => {
  const f = thinkingFixture();
  f.dom.newProvider.listeners.click();
  f.dom.providerId.value = 'local';
  await f.submit('providerForm');
  assert.match(f.dom.settingsSaveError.textContent, /^Could not save provider.*already exists/);
  f.dom.newModel.listeners.click();
  f.dom.modelSourceCustom.checked = true;
  f.dom.modelSourceCustom.listeners.change();
  f.dom.modelName.value = 'qwen';
  await f.submit('modelForm');
  assert.match(f.dom.settingsSaveError.textContent, /^Could not save model.*already added/);
  assert.equal(f.requests.at(-1).body.id, undefined);
  assert.equal(f.state.config.models.length, 1);
});

test('provider validation shows a temporary alert and a successful retry closes the editor', async () => {
  const f = thinkingFixture();
  f.dom.newProvider.listeners.click();
  f.run("applyProviderPreset('openai', 'OpenAI')");
  await f.submit('providerForm');
  assert.equal(f.dom.settingsSaveError.textContent, 'Could not save provider. Enter an API key.');
  assert.equal(f.dom.providerStatus.textContent, '');
  assert.equal(f.dom.providerForm.hidden, false);
  assert.equal(f.requests.length, 0);
  await f.flushTimers();
  assert.equal(f.dom.settingsSaveError.textContent, '');
  assert.equal(f.dom.providerForm.hidden, false);

  f.dom.providerApiToken.value = 'fixture-key';
  f.dom.providerDefaultModel.value = 'gpt-5';
  await f.submit('providerForm');
  assert.equal(f.dom.providerList.hidden, false);
  assert.equal(f.dom.settingsSaveError.textContent, '');
});

test('invalid numeric input shows the model save alert instead of submitting an empty limit', async () => {
  const f = thinkingFixture();
  f.run("editModel('fast')");
  f.dom.modelMaxOutput.validity.badInput = true;
  await f.submit('modelForm');
  assert.equal(f.dom.settingsSaveError.textContent, 'Could not save model. Max output tokens must be a positive integer.');
  assert.equal(f.dom.modelForm.hidden, false);
  assert.equal(f.requests.length, 0);
});

test('creating a custom provider returns to the provider list without discarding confirmation', async () => {
  const f = thinkingFixture();
  f.run("selectSettingsSection('providers-block')");
  f.dom.newProvider.listeners.click();
  f.run("applyProviderPreset('custom', 'Custom endpoint')");
  f.dom.providerId.value = 'custom';
  f.dom.providerDisplay.value = 'Custom provider';
  f.dom.providerCredentialName.value = 'CUSTOM_KEY';
  f.dom.providerDefaultModel.value = 'vendor/model';
  f.dom.providerForm.listeners.input({ target: f.dom.providerDisplay });
  f.allowDiscard(false);
  f.dom.settingsContent.scrollTop = 200;
  await f.submit('providerForm');
  assert.equal(f.state.config.providers.at(-1).id, 'custom');
  assert.equal(f.dom.providerForm.hidden, true);
  assert.equal(f.dom.providerList.hidden, false);
  assert.equal(f.dom.providerForm.dataset.dirty, 'false');
  assert.equal(f.dom.settingsContent.scrollTop, 0);
  assert.equal(f.dom.newProvider.focused, true);
});

test('model catalog searches exact API IDs and marks added entries; late results cannot reopen a form', async () => {
  const f = thinkingFixture();
  await f.run("loadModelCatalog(modelCatalog, { provider: 'local' })");
  assert.equal(f.dom.modelModelOptions.children.find(option => option.value === 'qwen').disabled, false);
  f.dom.modelProvider.value = 'local';
  f.run('renderCatalog(modelCatalog)');
  assert.equal(f.dom.modelModelOptions.children.find(option => option.value === 'qwen').disabled, true);
  f.dom.modelModelSearch.value = 'NEXT';
  f.dom.modelModelSearch.listeners.input();
  assert.deepEqual(f.dom.modelModelOptions.children.map(option => option.value), ['', 'vendor/next:v2']);
  f.pause();
  const request = f.run("loadModelCatalog(modelCatalog, { provider: 'local' })");
  f.dom.cancelModel.listeners.click();
  f.resume();
  await request;
  assert.equal(f.dom.modelCatalogPicker.hidden, true);
});

test('adding a model defaults to the selected provider and reloads the directory when the provider changes', async () => {
  const f = thinkingFixture();
  f.state.config.providers.push({ id: 'deepseek', display_name: 'DeepSeek' });
  f.state.selection = { provider: 'local' };
  f.dom.newModel.listeners.click();
  assert.equal(f.dom.modelSourceCatalog.checked, true);
  assert.equal(f.dom.modelCatalog.hidden, false);
  assert.equal(f.dom.modelManualField.hidden, true);
  assert.deepEqual(f.requests[0].body, { provider: 'local' });
  f.dom.modelProvider.value = 'deepseek';
  await f.dom.modelProvider.listeners.change();
  assert.deepEqual(f.requests[1].body, { provider: 'deepseek' });
  assert.deepEqual(f.dom.modelModelOptions.children.map(option => option.value), ['', 'deepseek-v4.1-flash']);
  f.dom.modelModelOptions.value = 'deepseek-v4.1-flash';
  await f.submit('modelForm');
  assert.equal(f.requests.at(-1).path, '/config/models');
  assert.equal(f.requests.at(-1).body.provider, 'deepseek');
  assert.equal(f.requests.at(-1).body.name, 'deepseek-v4.1-flash');
  assert.equal(f.dom.modelForm.hidden, true);
  assert.equal(f.dom.modelList.hidden, false);
});

test('Custom is opt-in and stale directory results cannot overwrite or submit it', async () => {
  const f = thinkingFixture();
  f.dom.newModel.listeners.click();
  f.pause();
  const pending = f.dom.modelLoadModels.listeners.click();
  f.dom.modelSourceCustom.checked = true;
  f.dom.modelSourceCustom.listeners.change();
  f.dom.modelName.value = 'vendor/custom';
  f.resume();
  await pending;
  assert.equal(f.dom.modelCatalog.hidden, true);
  assert.equal(f.dom.modelCatalogPicker.hidden, true);
  assert.equal(f.dom.modelName.value, 'vendor/custom');
  const count = f.requests.length;
  await f.dom.modelProvider.listeners.change();
  assert.equal(f.requests.length, count, 'Custom does not load models');
  f.dom.modelName.value = 'vendor/custom';
  f.dom.modelSourceCatalog.checked = true;
  await f.dom.modelSourceCatalog.listeners.change();
  assert.equal(f.dom.modelManualField.hidden, true);
  await f.submit('modelForm');
  assert.equal(f.requests.at(-1).path, '/config/model-catalog', 'hidden manual ID must not be saved');
  assert.match(f.dom.settingsSaveError.textContent, /Choose a model from the provider list/);
});

test('a directory failure retains the connection and does not switch to Custom', async () => {
  const f = thinkingFixture();
  f.fail(422, 'The provider rejected the API key');
  f.dom.newModel.listeners.click();
  await f.run("loadModelCatalog(modelCatalog, { provider: 'local' })");
  assert.equal(f.state.connected, true);
  assert.equal(f.dom.modelSourceCatalog.checked, true);
  assert.equal(f.dom.modelManualField.hidden, true);
  assert.match(f.dom.modelCatalogStatus.textContent, /rejected the API key/);
  f.dom.modelSourceCustom.checked = true;
  f.dom.modelSourceCustom.listeners.change();
  assert.equal(f.dom.modelManualField.hidden, false);
  f.dom.modelName.value = 'vendor/model.v2:latest';
  f.fail(null, '');
  await f.submit('modelForm');
  assert.equal(f.requests.at(-1).body.name, 'vendor/model.v2:latest');
  assert.equal(f.requests.at(-1).body.id, undefined);
  assert.equal(f.dom.modelForm.hidden, true);
  assert.equal(f.dom.modelList.hidden, false);
});

test('saving freezes editors, prevents duplicate writes, preserves failures and clears successful drafts', async () => {
  const f = thinkingFixture();
  f.run("selectSettingsSection('providers-block')");
  f.run("editProvider('local')");
  f.dom.providerForm.listeners.input({ target: f.dom.providerDisplay });
  f.pause();
  const pending = f.submit('providerForm');
  assert.equal(f.dom.providerFields.disabled, true);
  assert.equal(f.dom.modelFields.disabled, true);
  assert.equal(f.dom.newProvider.disabled, true);
  assert.equal(f.dom.cancelProvider.disabled, true);
  assert.equal(f.dom.saveThinking.disabled, true);
  assert.equal(f.dom.saveProvider.textContent, 'Saving…');
  assert.equal(f.dom.providerForm.hidden, false);
  assert.equal(f.dom.providerList.hidden, true);
  await f.submit('providerForm');
  await f.submit('thinkingForm');
  f.dom.newProvider.listeners.click();
  assert.equal(f.dom.providerId.value, 'local');
  assert.equal(f.requests.length, 1);
  f.run("selectSettingsSection('thinking-form')");
  f.dom.settingsContent.scrollTop = 100;
  f.resume();
  await pending;
  assert.equal(f.dom.providerFields.disabled, false);
  assert.equal(f.dom.providerForm.dataset.dirty, 'false');
  assert.equal(f.dom.providerForm.hidden, true);
  assert.equal(f.dom.providerList.hidden, false);
  assert.equal(f.dom.settingsPanels.find(panel => !panel.hidden).id, 'thinking-form');
  assert.equal(f.dom.settingsContent.scrollTop, 100);
  assert.equal(f.dom.newProvider.focused, undefined);

  f.run("editModel('fast')");
  f.dom.modelName.value = 'draft-model';
  f.dom.modelForm.listeners.input({ target: f.dom.modelName });
  f.fail(500, 'configuration could not be saved');
  await f.submit('modelForm');
  assert.equal(f.dom.modelFields.disabled, false);
  assert.equal(f.dom.modelName.value, 'draft-model');
  assert.equal(f.dom.modelForm.dataset.dirty, 'true');
  assert.equal(f.dom.modelForm.hidden, false);
  assert.equal(f.dom.modelList.hidden, true);
  assert.equal(f.dom.modelStatus.textContent, '');
  assert.match(f.dom.settingsSaveError.textContent, /^Could not save model.*Check that the configuration directory is writable/);
});

test('unsupported thinking choices explain inherited overrides without altering them', () => {
  const f = thinkingFixture({ task_reasoning_effort: 'low' });
  f.state.config.providers[0].endpoint = 'https://api.deepseek.com.example.org';
  for (const scope of ['provider', 'model']) {
    const select = f.dom[`${scope}TaskThinking`];
    select.options = ['inherit', 'low', 'none'].map(value => ({ value }));
    f.run(scope === 'provider' ? "editProvider('local')" : "editModel('fast')");
    assert.deepEqual(select.options.map(option => option.disabled), [false, true, true]);
    assert.match(f.dom[`${scope}ThinkingHint`].textContent, /global override/);
    assert.equal(select.value, 'inherit');
  }
  assert.equal(f.state.config.task_reasoning_effort, 'low');
  assert.equal(f.requests.length, 0);
});

test('official DeepSeek enables Low and Off at every settings scope', () => {
  const f = thinkingFixture();
  f.state.config.providers[0].endpoint = 'https://api.deepseek.com/v1';
  for (const select of [f.dom.taskThinking, f.dom.providerTaskThinking, f.dom.modelTaskThinking]) {
    select.options = ['inherit', 'low', 'none'].map(value => ({ value }));
  }
  f.run("renderConfigEditors(); editProvider('local'); editModel('fast')");
  for (const select of [f.dom.taskThinking, f.dom.providerTaskThinking, f.dom.modelTaskThinking]) {
    assert.deepEqual(select.options.map(option => option.disabled), [false, false, false]);
  }
  assert.equal(f.run("supportsThinkingOverride('direct', 'chat_completions', 'http://api.deepseek.com')"), false);
  assert.equal(f.run("supportsThinkingOverride('relay', 'chat_completions', 'https://api.deepseek.com')"), false);
});

test('referenced providers explain deletion refusal without sending a request', async () => {
  const f = thinkingFixture();
  f.run("editProvider('local')");
  assert.equal(f.dom.deleteProvider.disabled, true);
  assert.equal(f.dom.providerDeleteHint.hidden, false);
  assert.match(f.dom.providerDeleteHint.textContent, /fast/);
  await f.dom.deleteProvider.listeners.click();
  assert.equal(f.requests.length, 0);
  assert.match(f.dom.providerStatus.textContent, /Reassign/);
});

test('provider deletion uses the authenticated DELETE route and updates the list', async () => {
  const { dom, state, requests, run } = thinkingFixture({ models: [] });
  run("editProvider('local')");
  assert.equal(dom.deleteProvider.hidden, false);
  await dom.deleteProvider.listeners.click();
  const request = requests.at(-1);
  assert.equal(request.path, '/config/providers/local');
  assert.equal(request.method, 'DELETE');
  assert.equal(request.headers.Authorization, 'Bearer test-token');
  assert.deepEqual(state.config.providers, []);
  assert.equal(dom.providerStatus.dataset.state, 'ok');
  assert.equal(dom.deleteProvider.hidden, true);
});

test('provider enabled status is loaded and saved without affecting other fields', async () => {
  const { dom, state, requests, submit, run } = thinkingFixture();
  run("editProvider('local')");
  assert.equal(dom.providerEnabled.value, 'true');
  dom.providerEnabled.value = 'false';
  await submit('providerForm');
  assert.equal(requests.at(-1).body.enabled, false);
  assert.equal(state.config.providers[0].enabled, false);
  run("editProvider('local')");
  assert.equal(dom.providerEnabled.value, 'false');
  dom.providerEnabled.value = 'true';
  await submit('providerForm');
  assert.equal(requests.at(-1).body.enabled, true);
  assert.equal(requests.at(-1).body.credential.env, 'LOCAL_KEY');
});

test('failed thinking saves leave config unchanged and preserve drafts; auth errors disconnect', async () => {
  for (const scope of ['thinking', 'provider', 'model']) {
    for (const status of [400, 401]) {
      const fixture = thinkingFixture({ task_reasoning_effort: 'low' });
      const { dom, state, run, submit } = fixture;
      run("editProvider('local'); editModel('fast');");
      const control = scope === 'thinking' ? dom.taskThinking : dom[`${scope}TaskThinking`];
      control.value = 'none';
      const before = state.config;
      const serialized = JSON.stringify(before);
      fixture.fail(status, 'Thinking override rejected');
      await submit(`${scope}Form`);
      assert.equal(state.config, before);
      assert.equal(JSON.stringify(state.config), serialized);
      assert.equal(control.value, 'none');
      if (scope === 'thinking') {
        assert.equal(dom.thinkingStatus.textContent, 'Thinking override rejected');
        assert.equal(dom.thinkingStatus.dataset.state, 'error');
      } else {
        assert.equal(dom[`${scope}Status`].textContent, '');
        const detail = status === 401 ? 'Reconnect in Settings → Connection.' : 'Thinking override rejected';
        assert.equal(dom.settingsSaveError.textContent, `Could not save ${scope}. ${detail}`);
        assert.equal(dom[`${scope}Form`].hidden, false);
        assert.equal(dom[`${scope}List`].hidden, true);
      }
      assert.equal(state.connected, status !== 401);
      assert.equal(state.thinkingSaving, false);
    }
  }
});

test('disconnected thinking settings cannot save', async () => {
  const { dom, state, requests, run, submit } = thinkingFixture();
  state.connected = false;
  run('updateControls()');
  assert.equal(dom.saveThinking.disabled, true);
  assert.equal(dom.taskThinking.disabled, true);
  await submit('thinkingForm');
  assert.equal(requests.length, 0);
});

test('Chinese save feedback preserves the provider draft without writing it', async () => {
  const handlers = {};
  const picker = { addEventListener(kind, listener) { handlers[kind] = listener; } };
  const root = { documentElement: {}, querySelectorAll: () => [] };
  await installLocalePicker(root, picker, {
    navigator: { languages: ['zh-CN'] },
    addEventListener() {},
  });
  try {
    const f = thinkingFixture();
    f.dom.newProvider.listeners.click();
    f.run("applyProviderPreset('custom', 'Custom endpoint')");
    f.dom.providerId.value = 'unsaved-id';
    await f.submit('providerForm');
    assert.equal(f.dom.settingsSaveError.textContent, '提供商保存失败。请输入显示名称。');
    assert.equal(f.dom.providerId.value, 'unsaved-id');
    assert.equal(f.dom.providerForm.hidden, false);
    assert.equal(f.requests.length, 0);
  } finally {
    picker.value = 'en';
    await handlers.change();
  }
});
