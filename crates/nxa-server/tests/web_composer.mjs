// Run with: node --test crates/nxa-server/tests/web_*.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';

test('composer short names retain model size and variants but omit deployment tags', () => {
  const source = readFileSync(new URL('../web/app.js', import.meta.url), 'utf8');
  const context = vm.createContext({});
  vm.runInContext(source.slice(source.indexOf('function composerModelName('), source.indexOf('function updateModelTrigger(')), context);
  const short = context.composerModelName;
  assert.equal(short('qwen3.8-27b-iq3m-92k:latest'), 'Qwen3.8 27B');
  assert.equal(short('local/qwen3-coder-30b-Q4_K_M'), 'Qwen3-coder 30B');
  assert.equal(short('llama3.2:3b'), 'Llama3.2 3B');
  assert.equal(short('anthropic/claude-sonnet-4-5-20250929'), 'Sonnet 4.5');
  assert.equal(short('deepseek-v4.1-flash'), 'DeepSeek V4.1 Flash');
  assert.equal(short('gpt-5.3-codex-mini'), 'gpt-5.3-codex-mini');
  assert.equal(short('Free · vendor/model'), 'Free · vendor/model');
  assert.equal(short('My custom model'), 'My custom model');
});

test('composer activity follows run lifecycle, including subsequent submissions', () => {
  const source = readFileSync(new URL('../web/app.js', import.meta.url), 'utf8');
  const state = { connected: true, active: false, submitting: false, runTerminal: false, inFlightUnknown: false };
  const dom = { composer: { dataset: {} }, composerActivity: { hidden: true } };
  const context = vm.createContext({ state, dom });
  vm.runInContext(source.slice(source.indexOf('function updateComposerActivity('), source.indexOf('function updateControls(')), context);
  const check = (changes, running) => {
    Object.assign(state, changes);
    vm.runInContext('updateComposerActivity()', context);
    assert.equal(dom.composer.dataset.activity, running ? 'running' : 'idle');
    assert.equal(dom.composerActivity.hidden, !running);
  };
  check({}, false);
  check({ submitting: true }, true);
  check({ submitting: false, active: true }, true);
  check({ cancelling: true }, true);
  check({ runTerminal: true, active: false }, false);
  check({ submitting: true }, true);
  check({ connected: false }, false);
  check({ connected: true, inFlightUnknown: true }, false);
});

test('clicking the composer frame focuses the message field outside its controls', () => {
  const source = readFileSync(new URL('../web/app.js', import.meta.url), 'utf8');
  const start = source.indexOf('function focusComposerFromClick(');
  const end = source.indexOf("dom.composer.addEventListener('click', focusComposerFromClick)", start);
  assert.ok(start >= 0 && end > start);
  let focused = 0;
  const dom = {
    message: { disabled: false, focus() { focused++; } },
  };
  const handler = source.slice(start, end);
  const controls = 'button, select, input, textarea, a, label, summary, [role="button"], [contenteditable="true"]';
  assert.match(handler, /closest\('button, select, input, textarea, a, label, summary, \[role="button"\], \[contenteditable="true"\]'\)/);
  const context = vm.createContext({ dom });
  vm.runInContext(handler, context);
  const click = (target) => vm.runInContext('focusComposerFromClick(event)', vm.createContext({
    ...context,
    event: { target },
  }));
  click({ closest: () => null });
  assert.equal(focused, 1, 'empty composer space focuses the message field');
  click({ closest: (selector) => selector === controls ? {} : null });
  assert.equal(focused, 1, 'interactive controls keep their own click behavior');
  dom.message.disabled = true;
  click({ closest: () => null });
  assert.equal(focused, 1, 'a disabled message field is not focused');
});
