import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';

const source = readFileSync(new URL('../web/app.js', import.meta.url), 'utf8');
const parser = source.slice(source.indexOf('function composerToken('), source.indexOf('function closeComposerMenu('));
const context = vm.createContext({});
vm.runInContext(parser, context);
const token = (text, start = text.length, end = start) => JSON.parse(vm.runInContext(
  `JSON.stringify(composerToken(${JSON.stringify(text)}, ${start}, ${end}))`, context,
));

test('slash commands only match the command at the head of the draft', () => {
  assert.deepEqual(token(' /mod'), { kind: '/', start: 1, end: 5, query: 'mod' });
  assert.equal(token('read /tmp'), null);
  assert.equal(token('/btw why?'), null);
  assert.equal(token('/model', 3, 6), null);
  assert.equal(token('/model rest', 6), null);
});

test('project references match at a word boundary without capturing email addresses', () => {
  const text = '查看 @src/ma';
  assert.deepEqual(token(text), { kind: '@', start: 3, end: text.length, directory: 'src', query: 'ma' });
  assert.equal(token('person@example.test'), null);
  assert.equal(token('@src/main.rs', 5), null);
  assert.equal(token('@src/main.rs next'), null);
});

function composerKeyFixture() {
  const state = { readOnlyNextTask: false };
  const composerPalette = { hidden: true };
  const composerMenu = { rows: [], selected: 0 };
  const actions = [];
  let canChoose = true;
  const context = vm.createContext({
    state, composerPalette, composerMenu,
    sendMessage({ steer }) { actions.push(steer ? 'steer' : 'queue'); },
    canChooseToolsMode: () => canChoose,
    chooseToolsMode(readOnly) { state.readOnlyNextTask = readOnly; actions.push(readOnly ? 'read-only' : 'auto'); },
    closeComposerMenu() { composerPalette.hidden = true; actions.push('close'); },
    acceptComposerOption(index) { actions.push(`accept ${index}`); },
    dom: { composer: { requestSubmit() { actions.push('submit'); } } },
  });
  vm.runInContext(`let leaveComposerOnTab = false;
    ${source.slice(source.indexOf('function handleComposerKeydown('), source.indexOf("dom.message.addEventListener('keydown', handleComposerKeydown)"))}`, context);
  const press = (key, props = {}) => {
    let prevented = false;
    context.event = { key, ...props, preventDefault() { prevented = true; } };
    vm.runInContext('handleComposerKeydown(event)', context);
    return prevented;
  };
  return { state, press, actions, composerPalette, composerMenu, disable() { canChoose = false; } };
}

test('Enter steers only an active run; modified Enter queues and Shift keeps a newline', () => {
  const f = composerKeyFixture();
  f.press('Enter');
  f.state.active = true;
  f.press('Enter');
  f.press('Enter', { metaKey: true });
  f.press('Enter', { ctrlKey: true });
  assert.equal(f.press('Enter', { shiftKey: true }), false);
  assert.equal(f.press('Enter', { isComposing: true }), false);
  f.press('Enter', { repeat: true });
  assert.deepEqual(f.actions, ['submit', 'steer', 'submit', 'submit']);
});

test('plain Tab cycles task mode and Escape or Shift+Tab keeps normal keyboard navigation', () => {
  const f = composerKeyFixture();
  assert.equal(f.press('Tab'), true);
  assert.equal(f.press('Tab', { repeat: true }), true);
  assert.equal(f.press('Tab'), true);
  assert.equal(f.press('Tab', { shiftKey: true }), false);
  assert.equal(f.press('Tab', { ctrlKey: true }), false);
  assert.equal(f.press('Tab', { isComposing: true }), false);
  f.press('Escape');
  assert.equal(f.press('Tab'), false);
  assert.equal(f.press('Tab'), true);
  f.disable();
  assert.equal(f.press('Tab'), false);
  assert.deepEqual(f.actions, ['read-only', 'auto', 'read-only']);
});

test('directory completion has priority over task mode and Escape dismisses it before leaving', () => {
  const f = composerKeyFixture();
  f.composerPalette.hidden = false;
  f.composerMenu.rows = [{ directory: true }];
  assert.equal(f.press('Tab'), true);
  assert.equal(f.press('Tab', { repeat: true }), true);
  assert.equal(f.press('Escape'), true);
  assert.equal(f.press('Tab'), false);
  assert.equal(f.press('Enter'), true);
  assert.deepEqual(f.actions, ['accept 0', 'close', 'submit']);
});

function escapeCancelFixture() {
  let now = 1000;
  let timerId = 0;
  let cancelled = 0;
  let overlay = false;
  const timers = new Map();
  const state = {
    session: 'session', run: 'run', active: true,
    runTerminal: false, cancelInFlight: false, cancelRequested: false,
  };
  const dom = { imageLightbox: { hidden: true }, sidebarBackdrop: { hidden: true } };
  const document = { querySelector: () => overlay ? {} : null };
  const context = vm.createContext({
    state, dom, document,
    cancelRun() { cancelled++; return Promise.resolve(); },
    setTimeout(fn, ms) { timers.set(++timerId, { fn, ms }); return timerId; },
    clearTimeout(id) { timers.delete(id); },
    Date: { now: () => now },
  });
  const handler = source.slice(
    source.indexOf('const ESC_CANCEL_WINDOW_MS'),
    source.indexOf("document.addEventListener('keydown', handleRunCancelEscape)"),
  );
  vm.runInContext(handler, context);
  return {
    state, timers, press(props = {}) {
      context.event = {
        key: 'Escape', repeat: false, shiftKey: false, ctrlKey: false,
        altKey: false, metaKey: false, isComposing: false, defaultPrevented: false,
        ...props,
      };
      vm.runInContext('handleRunCancelEscape(event)', context);
    },
    advance(ms) { now += ms; },
    overlay(value) { overlay = value; },
    cancelled: () => cancelled,
  };
}

test('two Escape presses within five seconds cancel the active run', () => {
  const f = escapeCancelFixture();
  f.press();
  assert.equal(f.cancelled(), 0);
  assert.equal(f.timers.size, 1);
  assert.equal([...f.timers.values()][0].ms, 5000);
  f.advance(4999);
  f.press();
  assert.equal(f.cancelled(), 1);
  assert.equal(f.timers.size, 0, 'a completed double press clears its timeout');

  f.press();
  f.advance(5001);
  f.press();
  assert.equal(f.cancelled(), 1, 'an expired first press only rearms');
  f.advance(5000);
  f.press();
  assert.equal(f.cancelled(), 2, 'the five-second boundary is inclusive');
});

test('Escape cancellation ignores repeats, consumed keys, overlays, and other runs', () => {
  const f = escapeCancelFixture();
  f.press();
  f.press({ repeat: true });
  f.press({ repeat: true });
  assert.equal(f.cancelled(), 0, 'holding Escape does not count as a second press');

  f.press({ defaultPrevented: true });
  assert.equal(f.timers.size, 0, 'a consumed Escape clears the pending press');
  f.press();
  f.overlay(true);
  f.press();
  assert.equal(f.cancelled(), 0);
  assert.equal(f.timers.size, 0, 'a dialog or popover Escape does not arm cancellation');
  f.overlay(false);

  f.press();
  f.state.run = 'next-run';
  f.press();
  assert.equal(f.cancelled(), 0, 'a different run needs two fresh presses');
  f.state.cancelInFlight = true;
  f.press();
  assert.equal(f.cancelled(), 0);
  assert.equal(f.timers.size, 0);
  f.state.cancelInFlight = false;
  f.state.active = false;
  f.press();
  f.press();
  assert.equal(f.cancelled(), 0);
});

test('clipboard detection falls back to file items without intercepting plain text', () => {
  const context = vm.createContext({});
  vm.runInContext(source.slice(source.indexOf('function pastedFiles('), source.indexOf('async function readDraftAttachments(')), context);
  assert.equal(vm.runInContext(`pastedFiles({ files: [], items: [{ kind: 'string' }] }).length`, context), 0);
  assert.equal(vm.runInContext(`pastedFiles({ files: [], items: [{ kind: 'file', getAsFile: () => ({ name: 'notes.txt' }) }] })[0].name`, context), 'notes.txt');
});

test('the composer recognizes PNG and JPEG without using model metadata', () => {
  const context = vm.createContext({});
  vm.runInContext(source.slice(source.indexOf('function imageMime('), source.indexOf('function setAttachmentStatus(')), context);
  assert.equal(vm.runInContext(`imageMime({ name: 'Clipboard', type: 'image/png' })`, context), 'image/png');
  assert.equal(vm.runInContext(`imageMime({ name: 'photo.JPG', type: '' })`, context), 'image/jpeg');
  assert.equal(vm.runInContext(`imageMime({ name: 'drawing.svg', type: 'image/svg+xml' })`, context), '');
});

test('message input is capped at 64 KiB and marks the composer frame', () => {
  const composer = { dataset: {} };
  const field = {
    value: 'a'.repeat(1024),
    selectionStart: 1024,
    selectionEnd: 1024,
    setSelectionRange(start, end) {
      this.selectionStart = start;
      this.selectionEnd = end;
    },
  };
  const context = vm.createContext({ dom: { composer, message: field } });
  vm.runInContext(source.slice(
    source.indexOf('const MAX_MESSAGE_BYTES = 65_536;'),
    source.indexOf('function resetRunState('),
  ), context);
  vm.runInContext('syncMessageLimitState()', context);
  assert.equal(composer.dataset.limit, 'false');
  field.value = 'é'.repeat(32768);
  field.selectionStart = field.value.length;
  field.selectionEnd = field.value.length;
  vm.runInContext('syncMessageLimitState()', context);
  assert.equal(composer.dataset.limit, 'true');
  assert.equal(vm.runInContext("messageInsertWouldExceed(dom.message, 'x')", context), true);
  field.value += 'x';
  field.selectionStart = field.value.length;
  field.selectionEnd = field.value.length;
  vm.runInContext('syncMessageLimitState()', context);
  assert.equal(field.value, 'é'.repeat(32768));
  assert.equal(composer.dataset.limit, 'true');
  field.value = 'short';
  field.selectionStart = field.value.length;
  field.selectionEnd = field.value.length;
  vm.runInContext('syncMessageLimitState()', context);
  assert.equal(composer.dataset.limit, 'false');
});

test('draft attachments show size and remaining capacity', () => {
  const constants = source.slice(
    source.indexOf('const MAX_ATTACHMENT_BYTES'),
    source.indexOf('function imageMime('),
  );
  const helper = source.slice(
    source.indexOf('function attachmentFileSize('),
    source.indexOf('function showAttachmentTooltip('),
  );
  const summary = source.slice(
    source.indexOf('function draftAttachmentSummary('),
    source.indexOf('function renderDraftAttachments('),
  );
  const context = vm.createContext({});
  vm.runInContext(`${constants}
    ${source.slice(source.indexOf('function imageMime('), source.indexOf('function setAttachmentStatus('))}
    ${helper}
    ${summary}`, context);
  const text = vm.runInContext(`draftAttachmentSummary([
    { name: 'a.png', type: 'image/png', size: 2048 },
    { name: 'b.jpg', type: 'image/jpeg', size: 1024 },
    { name: 'notes.txt', type: 'text/plain', size: 1024 },
  ])`, context);
  assert.match(text, /Images 2\/4/);
  assert.match(text, /3\.0 KiB/);
  assert.match(text, /2 slots left/);
  assert.match(text, /Text 1\/4/);
  assert.match(text, /1\.0 KiB \/ 24\.0 KiB/);
  assert.match(text, /23\.0 KiB left/);
});

test('attachment selection reports every rejected file, not only the last', () => {
  const constants = source.slice(
    source.indexOf('const MAX_ATTACHMENT_BYTES'),
    source.indexOf('function imageMime('),
  );
  const state = {
    attachmentDraft: [{ name: 'notes.txt', type: 'text/plain', size: 20 * 1024 }],
    attachmentDraftId: 'old',
  };
  let status = '';
  const context = vm.createContext({
    state,
    dom: { attachFile: { disabled: false } },
    setAttachmentStatus(message) { status = message; },
    renderDraftAttachments() {},
    updateControls() {},
  });
  vm.runInContext(`
    ${constants}
    ${source.slice(source.indexOf('function imageMime('), source.indexOf('function setAttachmentStatus('))}
    ${source.slice(source.indexOf('function attachmentFileSize('), source.indexOf('function showAttachmentTooltip('))}
    ${source.slice(source.indexOf('function addDraftAttachments('), source.indexOf('function pastedFiles('))}
    addDraftAttachments([
      { name: 'empty.png', type: 'image/png', size: 0 },
      { name: 'drawing.svg', type: 'image/svg+xml', size: 10 },
      { name: 'big.txt', type: 'text/plain', size: 5 * 1024 },
      { name: 'small.txt', type: 'text/plain', size: 100 },
      { name: 'empty.txt', type: 'text/plain', size: 0 },
    ]);
  `, context);
  assert.match(status, /empty\.png: empty images cannot be attached/);
  assert.match(status, /drawing\.svg: only PNG and JPEG images are supported/);
  assert.match(status, /big\.txt: 5\.0 KiB exceeds the remaining 4\.0 KiB/);
  assert.match(status, /empty\.txt: empty text files cannot be attached/);
  assert.doesNotMatch(status, /small\.txt/);
  assert.deepEqual(Array.from(state.attachmentDraft, file => file.name), ['notes.txt', 'small.txt']);
});

test('composer palette renders a truncation note after browse results', () => {
  const composerPalette = {
    hidden: true,
    children: [],
    replaceChildren(...children) { this.children = children; },
    append(...children) { this.children.push(...children); },
  };
  const context = vm.createContext({
    composerMenu: { rows: [], selected: 0 },
    composerPalette,
    dom: { message: { removeAttribute() {} } },
    node: (tag, className = '', text = '') => ({
      tag, className, textContent: text, children: [],
      setAttribute() {}, addEventListener() {},
    }),
    selectComposerOption() {},
  });
  vm.runInContext(source.slice(
    source.indexOf('function showComposerOptions('),
    source.indexOf('let skillRequest = null;'),
  ), context);
  vm.runInContext(`showComposerOptions('Files', [], 'No matching files or folders',
    'More matches exist than can be shown. Refine the search or open a folder.')`, context);
  const note = composerPalette.children.at(-1);
  assert.equal(note.className, 'composer-palette-note');
  assert.match(note.textContent, /More matches exist than can be shown/);
});

test('attachment reads preserve UTF-8 and reject binary data without sending it', async () => {
  const context = vm.createContext({ TextDecoder, Uint8Array, ApiError: Error });
  vm.runInContext(source.slice(source.indexOf('async function readDraftAttachments('), source.indexOf('function composerToken(')), context);
  const file = (bytes) => `[{ name: 'notes.txt', arrayBuffer: async () => new Uint8Array([${bytes}]).buffer }]`;
  const result = await vm.runInContext(`readDraftAttachments(${file([233, 155, 170, 10, 9])})`, context);
  assert.equal(result[0].text, '雪\n\t');
  assert.equal(result[0].name, 'notes.txt');
  await assert.rejects(vm.runInContext(`readDraftAttachments(${file([0, 65])})`, context));
  await assert.rejects(vm.runInContext(`readDraftAttachments(${file([255, 216])})`, context));
});

test('images up to 10 MiB are unchanged; larger images are resized to JPEG before upload', async () => {
  const encoded = [];
  const draws = [];
  const context = vm.createContext({
    ApiError: Error,
    Image: class {
      naturalWidth = 6000;
      naturalHeight = 3000;
      async decode() {}
    },
    document: { createElement: () => ({
      getContext: () => ({ fillRect() {}, drawImage: (_, x, y, w, h) => draws.push([x, y, w, h]) }),
      toBlob: (callback, type) => callback({ type, size: 250_000 }),
    }) },
    URL: { createObjectURL: () => 'blob:image', revokeObjectURL() {} },
    FileReader: class {
      readAsDataURL(file) {
        encoded.push(file);
        this.result = `data:${file.type};base64,fixture`;
        this.onload();
      }
    },
  });
  vm.runInContext(source.slice(source.indexOf('const MAX_DRAFT_IMAGE_BYTES'), source.indexOf('function setAttachmentStatus(')), context);
  vm.runInContext(source.slice(source.indexOf('function fitImage('), source.indexOf('function composerToken(')), context);
  const limit = 10 * 1024 * 1024;
  context.file = { name: 'screenshot.png', type: 'image/png', size: limit };
  assert.equal((await vm.runInContext('readDraftImage(file)', context)).mime, 'image/png');
  assert.equal(encoded[0], context.file);
  context.file = { ...context.file, size: limit + 1 };
  assert.equal((await vm.runInContext('readDraftImage(file)', context)).mime, 'image/jpeg');
  assert.equal(encoded[1].size, 250_000);
  assert.deepEqual(draws, [[0, 0, 2048, 1024]]);
});

test('editing a rejected image restores the draft only when explicitly requested', () => {
  const state = {
    session: 'one', assistantItems: new Map(), attachmentDraft: [],
    imageRetry: { text: 'original prompt', files: [{ name: 'notes.txt' }] },
  };
  const message = { value: '', focus() {} };
  let edit;
  let status;
  let card;
  const node = (tag) => ({
    tag,
    children: [],
    dataset: {},
    append(...children) { this.children.push(...children); },
    addEventListener: (_, handler) => { if (tag === 'button') edit = handler; },
  });
  const context = vm.createContext({
    state, dom: { message }, node, usageChip() {}, selectedOutcome() {}, retryLabel() {},
    appendNode(element) { card = element; }, updateControls() {}, clearDraftAttachments() { state.attachmentDraft = []; },
    addDraftAttachments(files) { state.attachmentDraft = files; },
    setAttachmentStatus(text) { status = text; },
  });
  vm.runInContext(source.slice(source.indexOf('function appendRunSummary('), source.indexOf('async function verifyTerminalSnapshot(')), context);
  vm.runInContext(`appendRunSummary({ outcome: 'failed', error: { category: 'InvalidInput', message: 'Image rejected' } }, false)`, context);
  assert.equal(card.children[1].tag, 'details');
  assert.notEqual(card.children[1].open, true);
  assert.deepEqual(card.children[1].children.map(child => child.tag), ['summary', 'pre']);
  assert.equal(message.value, '');
  message.value = 'another draft';
  edit();
  assert.equal(message.value, 'another draft');
  assert.match(status, /Clear your current draft/);
  message.value = '';
  state.session = 'two';
  edit();
  assert.equal(message.value, '');
  state.session = 'one';
  edit();
  assert.equal(message.value, 'original prompt');
  assert.deepEqual(state.attachmentDraft, [{ name: 'notes.txt' }]);
  assert.match(status, /Review the draft/);
});
