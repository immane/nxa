// Build-time patch for the copied nxa Web shell. Keep crates/nxa-server/web/app.js
// untouched so released binaries do not change. Update these anchors and the
// test whenever upstream app.js changes; a stale anchor fails the website build.

function replaceOnce(source, label, before, after) {
  const index = source.indexOf(before);
  if (index < 0) throw new Error(`nxa-web-confirm-patch: missing anchor: ${label}`);
  if (source.indexOf(before, index + before.length) >= 0) {
    throw new Error(`nxa-web-confirm-patch: duplicate anchor: ${label}`);
  }
  return source.slice(0, index) + after + source.slice(index + before.length);
}

function replaceAll(source, label, before, after, count) {
  const matches = source.split(before).length - 1;
  if (matches !== count) {
    throw new Error(`nxa-web-confirm-patch: expected ${count} anchors for ${label}, found ${matches}`);
  }
  return source.split(before).join(after);
}

export function patchNxaWebConfirm(source) {
  let patched = source;

  patched = replaceOnce(patched, "project removal confirm",
    "  if (!window.confirm(`Remove ${project.label || project.name} from nxa and permanently delete its sessions? The project folder and its files will not be deleted.`)) return;",
    "  if (!await confirmAction(`Remove ${project.label || project.name} from nxa and permanently delete its sessions? The project folder and its files will not be deleted.`)) return;");

  patched = replaceOnce(patched, "project session start",
    `function startSessionInProject(id) {
  if (!state.connected || sessionSwitchLocked()) return;
  const choice = state.projectChoices.find((entry) => entry.id === id);
  if (!choice) return;
  if (state.session) {
    if (!window.confirm(\`Start a new session in \${choice.label}? The current session remains available in saved history.\`)) {`,
    `async function startSessionInProject(id) {
  if (!state.connected || sessionSwitchLocked()) return;
  const choice = state.projectChoices.find((entry) => entry.id === id);
  if (!choice) return;
  if (state.session) {
    if (!await confirmAction(\`Start a new session in \${choice.label}? The current session remains available in saved history.\`)) {`);

  patched = replaceOnce(patched, "provider add model button",
    `    addModel.addEventListener('click', () => {
      if (!openModelCatalog(provider.id)) return;
      selectSettingsSection('models-block');
    });`,
    `    addModel.addEventListener('click', async () => {
      if (!await openModelCatalog(provider.id)) return;
      selectSettingsSection('models-block');
    });`);

  patched = replaceOnce(patched, "provider preset editor",
    `function applyProviderPreset(key, serviceName = key) {
  if (dom.providerForm.dataset.original || !resetProviderForm({ open: true })) return;
  dom.providerForm.dataset.preset = key;`,
    `function applyProviderPreset(key, serviceName = key) {
  if (dom.providerForm.dataset.original) return;
  return changeEditor(dom.providerForm, () => showProviderPreset(key, serviceName));
}

function showProviderPreset(key, serviceName) {
  resetProviderForm({ open: true });
  dom.providerForm.dataset.preset = key;`);

  patched = replaceOnce(patched, "manual provider setup",
    `      if (offerProviderSetup && !state.session && !state.savedView
          && !state.choices.some((choice) => choice.provider !== '@free')) {
        selectSettingsSection('providers-block');
        if (!state.config?.providers?.length) resetProviderForm({ open: true });
        if (!dom.settings.open) dom.openSettings.click();
      }`,
    `      // The website keeps Provider setup manual while consent-gated Free remains available.`);

  patched = replaceOnce(patched, "editor leave guard",
    `function canLeaveEditor(form) {
  if (state.configSaving || state.thinkingSaving) return false;
  return form.dataset.dirty !== 'true' || globalThis.confirm(t('Discard unsaved changes in this editor?'));
}`,
    `function confirmAction(message) {
  return globalThis.nxaConfirm ? globalThis.nxaConfirm(message) : globalThis.confirm(message);
}

async function changeEditor(form, action) {
  if (state.configSaving || state.thinkingSaving) return false;
  if (form.dataset.dirty === 'true') {
    if (!await confirmAction(t('Discard unsaved changes in this editor?'))) return false;
    if (state.configSaving || state.thinkingSaving) return false;
  }
  return action();
}`);

  patched = replaceOnce(patched, "reset provider form",
    `function resetProviderForm({ open = false, force = false } = {}) {
  if (!force && !canLeaveEditor(dom.providerForm)) return false;
  dom.providerForm.hidden = !open;`,
    `function resetProviderForm({ open = false } = {}) {
  dom.providerForm.hidden = !open;`);

  patched = replaceOnce(patched, "edit provider",
    `function editProvider(id) {
  const provider = state.config?.providers?.find((entry) => entry.id === id);
  if (!provider) return;
  if (!canLeaveEditor(dom.providerForm)) return;
  dom.providerForm.hidden = false;`,
    `function editProvider(id) {
  return changeEditor(dom.providerForm, () => showProvider(id));
}

function showProvider(id) {
  const provider = state.config?.providers?.find((entry) => entry.id === id);
  if (!provider) return;
  dom.providerForm.hidden = false;`);

  patched = replaceOnce(patched, "delete provider confirm",
    "  if (!globalThis.confirm(t('Delete provider {id}? Models that still reference it must be removed first.', { id }))) return;",
    "  if (!await confirmAction(t('Delete provider {id}? Models that still reference it must be removed first.', { id }))) return;");

  patched = replaceOnce(patched, "reset model form",
    `function resetModelForm({ open = false, force = false } = {}) {
  if (!force && !canLeaveEditor(dom.modelForm)) return false;
  dom.modelForm.hidden = !open;`,
    `function resetModelForm({ open = false } = {}) {
  dom.modelForm.hidden = !open;`);

  patched = replaceOnce(patched, "open model catalog",
    `function openModelCatalog(provider) {
  if (!resetModelForm({ open: true })) return false;
  const providers = state.config?.providers || [];`,
    `function openModelCatalog(provider) {
  return changeEditor(dom.modelForm, () => showModelCatalog(provider));
}

function showModelCatalog(provider) {
  resetModelForm({ open: true });
  const providers = state.config?.providers || [];`);

  patched = replaceOnce(patched, "edit model",
    `function editModel(id) {
  const model = state.config?.models?.find((entry) => entry.id === id);
  if (!model) return;
  if (!canLeaveEditor(dom.modelForm)) return;
  dom.modelForm.hidden = false;`,
    `function editModel(id) {
  return changeEditor(dom.modelForm, () => showModel(id));
}

function showModel(id) {
  const model = state.config?.models?.find((entry) => entry.id === id);
  if (!model) return;
  dom.modelForm.hidden = false;`);

  patched = replaceOnce(patched, "saved session delete confirm",
    "  if (!window.confirm('Delete this saved session? This cannot be undone.')) return;",
    "  if (!await confirmAction('Delete this saved session? This cannot be undone.')) return;");

  patched = replaceOnce(patched, "saved session switch confirm",
    "    && !window.confirm('Switch sessions and discard the unsent draft?')) return;",
    "    && !await confirmAction('Switch sessions and discard the unsent draft?')) return;");

  patched = replaceOnce(patched, "new session start",
    "function startNewSession({ force = false } = {}) {",
    "async function startNewSession({ force = false } = {}) {");
  patched = replaceOnce(patched, "new session confirm",
    "    if (!window.confirm(question)) return;",
    "    if (!await confirmAction(question)) return;");

  patched = replaceOnce(patched, "free consent",
    `function confirmFree() {
  if (!state.credential) {
    addNotice('warning', 'Free requires an authenticated local server. Use the desktop app or start nxa server with --auth-token-env.', 'free-auth');
    return false;
  }
  if (!state.freeConsent) {
    state.freeConsent = window.confirm(t('Free sends chat history, code and tool results to Kilo or Vireonix. Free providers may log or use them for training. Avoid private data. Continue?'));
  }
  return state.freeConsent;
}`,
    `async function confirmFree() {
  if (!state.credential) {
    addNotice('warning', 'Free requires an authenticated local server. Use the desktop app or start nxa server with --auth-token-env.', 'free-auth');
    return false;
  }
  if (!state.freeConsent) {
    state.freeConsent = Boolean(await confirmAction(t('Free sends chat history, code and tool results to Kilo or Vireonix. Free providers may log or use them for training. Avoid private data. Continue?')));
  }
  return state.freeConsent;
}`);

  patched = replaceAll(patched, "free consent callers",
    "if (!confirmFree()) return;",
    "if (!await confirmFree()) return;",
    2);

  patched = replaceOnce(patched, "new provider button",
    "dom.newProvider.addEventListener('click', () => resetProviderForm({ open: true }));",
    "dom.newProvider.addEventListener('click', () => changeEditor(dom.providerForm, () => resetProviderForm({ open: true })));");

  patched = replaceOnce(patched, "provider add model handler",
    `dom.providerAddModel.addEventListener('click', () => {
  const provider = state.config?.providers?.find(({ id, enabled }) =>
    id === dom.providerForm.dataset.original && enabled !== false);
  if (!provider || !openModelCatalog(provider.id)) return;
  selectSettingsSection('models-block');
});`,
    `dom.providerAddModel.addEventListener('click', async () => {
  const provider = state.config?.providers?.find(({ id, enabled }) =>
    id === dom.providerForm.dataset.original && enabled !== false);
  if (!provider || !await openModelCatalog(provider.id)) return;
  selectSettingsSection('models-block');
});`);

  patched = replaceOnce(patched, "editor cancel buttons",
    `dom.cancelProvider.addEventListener('click', () => resetProviderForm());
dom.cancelModel.addEventListener('click', () => resetModelForm());`,
    `dom.cancelProvider.addEventListener('click', () => changeEditor(dom.providerForm, resetProviderForm));
dom.cancelModel.addEventListener('click', () => changeEditor(dom.modelForm, resetModelForm));`);

  patched = replaceOnce(patched, "delete model confirm",
    "  if (!globalThis.confirm(t('Delete model {id}? It will be removed from favourites and recent models. Existing conversations are kept.', { id }))) return;",
    "  if (!await confirmAction(t('Delete model {id}? It will be removed from favourites and recent models. Existing conversations are kept.', { id }))) return;");

  patched = replaceAll(patched, "reset provider after save/delete",
    "resetProviderForm({ force: true });",
    "resetProviderForm();",
    2);
  patched = replaceAll(patched, "reset model after save/delete",
    "resetModelForm({ force: true });",
    "resetModelForm();",
    2);

  if (patched.includes("window.confirm(")) {
    throw new Error("nxa-web-confirm-patch: native window.confirm calls remain");
  }
  const fallback = "return globalThis.nxaConfirm ? globalThis.nxaConfirm(message) : globalThis.confirm(message);";
  if (!patched.includes(fallback) || patched.split("globalThis.confirm(").length - 1 !== 1) {
    throw new Error("nxa-web-confirm-patch: unexpected globalThis.confirm usage");
  }
  if (!patched.includes("async function changeEditor(form, action)")) {
    throw new Error("nxa-web-confirm-patch: async editor guard missing");
  }
  return patched;
}
