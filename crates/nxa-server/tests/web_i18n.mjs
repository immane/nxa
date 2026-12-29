import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { installLocalePicker, label, resolveLocale, t } from '../web/i18n.mjs';

function element(textContent = '', attrs = {}) {
  return {
    textContent,
    value: '',
    listeners: {},
    addEventListener(type, listener) { this.listeners[type] = listener; },
    getAttribute(name) { return attrs[name] ?? null; },
    hasAttribute(name) { return Object.hasOwn(attrs, name); },
    setAttribute(name, value) { attrs[name] = value; },
  };
}

function fixture({ saved, languages = ['en'], blocked = false } = {}) {
  const text = element('Settings', { 'data-i18n': '' });
  const button = element('Send', { 'aria-label': 'Send', 'data-i18n-aria-label': '' });
  const draft = element('', { placeholder: 'Message', 'data-i18n-placeholder': '' });
  draft.value = 'Test draft';
  const conversation = element('Settings');
  const dynamic = element();
  const root = {
    documentElement: { lang: 'en' },
    querySelectorAll: () => [text, button, draft, conversation, dynamic],
  };
  const picker = element();
  const browser = {
    navigator: { languages },
    listeners: {},
    addEventListener(type, listener) { this.listeners[type] = listener; },
    get localStorage() {
      if (blocked) throw new Error('Storage blocked');
      return {
        getItem: () => saved,
        setItem: (_key, value) => { saved = value; },
      };
    },
  };
  return { root, picker, browser, text, button, draft, conversation, dynamic, saved: () => saved };
}

test('language preference takes precedence and unsupported browser languages fall back', () => {
  assert.equal(resolveLocale('en', ['zh-Hans-SG']), 'en');
  assert.equal(resolveLocale('zh-CN', ['en-US']), 'zh-CN');
  assert.equal(resolveLocale('system', ['fr', 'zh-Hans-SG']), 'zh-CN');
  assert.equal(resolveLocale('system', ['en-US', 'zh-CN']), 'en');
  assert.equal(resolveLocale('system', ['zh-Hant-TW', 'fr']), 'en');
  assert.equal(resolveLocale('system'), 'en');
});

test('switching localizes marked labels and attributes without replacing drafts or conversation text', async () => {
  const f = fixture();
  let loads = 0;
  const load = async () => {
    loads++;
    return { default: { Settings: '设置', Send: '发送', Message: '消息', 'Edit {name}': '编辑 {name}' } };
  };
  await installLocalePicker(f.root, f.picker, f.browser, load);
  assert.equal(loads, 0, 'English starts without loading the Chinese catalog');
  label(f.dynamic, 'Edit {name}', { name: 'Settings' });
  f.picker.value = 'zh-CN';
  await f.picker.listeners.change();
  assert.equal(f.saved(), 'zh-CN');
  assert.equal(f.root.documentElement.lang, 'zh-CN');
  assert.equal(f.text.textContent, '设置');
  assert.equal(f.button.getAttribute('aria-label'), '发送');
  assert.equal(f.draft.getAttribute('placeholder'), '消息');
  assert.equal(f.draft.value, 'Test draft');
  assert.equal(f.conversation.textContent, 'Settings');
  assert.equal(f.dynamic.textContent, '编辑 Settings');
  assert.equal(t('Missing {name}', { name: 'abc' }), 'Missing abc');
  assert.equal(t('constructor'), 'constructor');
  label(f.dynamic, 'Edit {name}', { name: 'Another model' });
  f.picker.value = 'en';
  await f.picker.listeners.change();
  assert.equal(f.root.documentElement.lang, 'en');
  assert.equal(f.text.textContent, 'Settings');
  assert.equal(f.dynamic.textContent, 'Edit Another model');
  f.picker.value = 'zh-CN';
  await f.picker.listeners.change();
  assert.equal(loads, 1, 'the catalog is reused within the page');
});

test('blocked storage and a slow or failed catalog do not prevent English fallback', async () => {
  const f = fixture({ languages: ['zh-CN'], blocked: true });
  let release;
  const initial = installLocalePicker(f.root, f.picker, f.browser, () =>
    new Promise(resolve => { release = resolve; }));
  f.picker.value = 'en';
  await f.picker.listeners.change();
  release({ default: { Settings: '设置' } });
  await initial;
  assert.equal(f.root.documentElement.lang, 'en', 'a late catalog cannot undo an explicit preference');
  assert.equal(f.text.textContent, 'Settings');

  const unavailable = fixture({ saved: 'zh-CN' });
  await installLocalePicker(unavailable.root, unavailable.picker, unavailable.browser, async () => {
    throw new Error('Catalog unavailable');
  });
  assert.equal(unavailable.root.documentElement.lang, 'en');
  assert.equal(unavailable.text.textContent, 'Settings');
});

test('only the follow-browser preference reacts to browser language changes', async () => {
  const f = fixture({ saved: 'en', languages: ['zh-CN'] });
  await installLocalePicker(f.root, f.picker, f.browser, async () => ({ default: { Settings: '设置' } }));
  assert.equal(f.picker.value, 'en');
  await f.browser.listeners.languagechange();
  assert.equal(f.text.textContent, 'Settings');
  f.picker.value = 'system';
  await f.picker.listeners.change();
  assert.equal(f.text.textContent, '设置');
  f.browser.navigator.languages = ['en-GB'];
  await f.browser.listeners.languagechange();
  assert.equal(f.text.textContent, 'Settings');
});

test('dynamic queue, shortcut, task, and side-question labels have Chinese translations', async () => {
  const { default: catalog } = await import('../web/zh-CN.mjs');
  for (const key of [
    'Queued', 'Steer', 'Read only', 'Resume', 'Remove',
    'Enter to steer · ⌘ Enter to queue', 'Enter to steer · Ctrl Enter to queue',
    'Queue for after the current run', 'Side question',
    'Sending steer…', 'Steering queued', 'Queueing…', 'Sending…',
    'Start a conversation before using /btw.', 'A side question is still pending.',
    'Usage not reported', '{input} in · {output} out', 'Could not answer: {error}',
    'Copy answer', 'Copied', 'Copy failed',
    'Background commands', 'Tasks · {count}', 'Tasks unavailable in this session.',
    'Stop not confirmed. Check the command status.', 'No background commands.',
    'Tools disabled', 'No workspace access.',
  ]) assert.equal(typeof catalog[key], 'string', key);
});

test('the embedded Chinese catalog covers marked static text and preserves template parameters', async () => {
  const { default: catalog } = await import('../web/zh-CN.mjs');
  const html = readFileSync(new URL('../web/index.html', import.meta.url), 'utf8');
  assert.match(html, /<select\b[^>]*\bid="ui-language"/);
  assert.equal(catalog.Settings, '设置');
  const normalized = text => text
    .replace(/&(amp|lt|gt|quot|apos|nbsp|#39);/g, (_, entity) => ({
      amp: '&', lt: '<', gt: '>', quot: '"', apos: "'", nbsp: ' ', '#39': "'",
    })[entity])
    .trim().replace(/\s+/g, ' ');
  const staticText = [...html.matchAll(/<([\w-]+)\b[^<>]*\sdata-i18n(?=\s|>)[^<>]*>([^<>]+)<\/\1>/g)];
  assert.equal(staticText.length, [...html.matchAll(/\sdata-i18n(?=\s|>)/g)].length, 'text markers must only contain text');
  for (const [, , text] of staticText) {
    assert(Object.hasOwn(catalog, normalized(text)), `missing translation: ${normalized(text)}`);
  }
  for (const [tag] of html.matchAll(/<[\w-]+\b[^<>]+>/g)) {
    for (const [, attribute] of tag.matchAll(/\sdata-i18n-(title|aria-label|placeholder|alt)(?=\s|>)/g)) {
      const value = tag.match(new RegExp(`\\s${attribute}="([^"]*)"`))?.[1];
      assert(value && Object.hasOwn(catalog, normalized(value)), `missing ${attribute} translation: ${value}`);
    }
  }
  const placeholders = text => [...text.matchAll(/\{(\w+)\}/g)].map(([, name]) => name).sort();
  for (const [english, chinese] of Object.entries(catalog)) {
    assert.equal(typeof chinese, 'string', english);
    assert(chinese.trim(), english);
    assert.deepEqual(placeholders(chinese), placeholders(english), english);
  }
});
