const PREFERENCE_KEY = 'nxa.ui-language';
const PREFERENCES = new Set(['system', 'en', 'zh-CN']);
const MARKERS = new Map([
  ['', 'data-i18n'],
  ['title', 'data-i18n-title'],
  ['aria-label', 'data-i18n-aria-label'],
  ['placeholder', 'data-i18n-placeholder'],
  ['alt', 'data-i18n-alt'],
]);
const SELECTOR = [...MARKERS.values()].map(marker => `[${marker}]`).join(',');
const sources = new WeakMap();
let messages = {};

export function resolveLocale(preference, languages = []) {
  if (preference === 'en' || preference === 'zh-CN') return preference;
  for (const language of languages) {
    const tag = language.toLowerCase();
    if (/^en(?:-|$)/.test(tag)) return 'en';
    if (/^zh(?:-|$)/.test(tag) && !/-(?:hant|tw|hk|mo)(?:-|$)/.test(tag)) return 'zh-CN';
  }
  return 'en';
}

export function t(english, values) {
  const template = Object.hasOwn(messages, english) ? messages[english] : english;
  return values ? template.replace(/\{(\w+)\}/g, (match, name) =>
    Object.hasOwn(values, name) ? String(values[name]) : match) : template;
}

function writeLabel(element, attribute, { english, values }) {
  const text = t(english, values);
  if (attribute) {
    if (element.getAttribute(attribute) !== text) element.setAttribute(attribute, text);
  } else if (element.textContent !== text) {
    element.textContent = text;
  }
}

// Bind only app-owned labels. Names, transcripts and diagnostics may be
// interpolated as text, but are never themselves used as translation keys.
export function label(element, english, values, attribute = '') {
  let bindings = sources.get(element);
  if (!bindings) sources.set(element, bindings = new Map());
  if (!bindings.has(attribute)) element.setAttribute(MARKERS.get(attribute), '');
  const binding = { english, values };
  bindings.set(attribute, binding);
  writeLabel(element, attribute, binding);
  return element;
}

function captureLabels(root) {
  for (const element of root.querySelectorAll(SELECTOR)) {
    let bindings = sources.get(element);
    if (!bindings) sources.set(element, bindings = new Map());
    for (const [attribute, marker] of MARKERS) {
      if (!element.hasAttribute(marker) || bindings.has(attribute)) continue;
      const english = (attribute ? element.getAttribute(attribute) : element.textContent)?.trim().replace(/\s+/g, ' ');
      if (english) bindings.set(attribute, { english });
    }
  }
}

export function installLocalePicker(root, picker, browser = globalThis, loadChinese = () => import('./zh-CN.mjs')) {
  if (!picker) return;
  captureLabels(root);
  let preference = 'system';
  try {
    const saved = browser.localStorage.getItem(PREFERENCE_KEY);
    if (PREFERENCES.has(saved)) preference = saved;
  } catch {
    // Language switching works even when preference storage is blocked.
  }
  picker.value = preference;
  let generation = 0;
  let chinese;
  async function apply() {
    const current = ++generation;
    const navigator = browser.navigator;
    let locale = resolveLocale(preference, navigator.languages?.length ? navigator.languages : [navigator.language || '']);
    let nextMessages = {};
    if (locale === 'zh-CN') {
      try {
        chinese ??= (await loadChinese()).default;
        nextMessages = chinese;
      } catch {
        locale = 'en';
      }
    }
    if (current !== generation) return;
    messages = nextMessages;
    root.documentElement.lang = locale;
    for (const element of root.querySelectorAll(SELECTOR)) {
      for (const [attribute, binding] of sources.get(element) || []) writeLabel(element, attribute, binding);
    }
  }
  picker.addEventListener('change', () => {
    if (!PREFERENCES.has(picker.value)) return;
    preference = picker.value;
    try {
      browser.localStorage.setItem(PREFERENCE_KEY, preference);
    } catch {
      // The choice still applies for this page.
    }
    return apply();
  });
  browser.addEventListener('languagechange', () => {
    if (preference === 'system') return apply();
  });
  return apply();
}
