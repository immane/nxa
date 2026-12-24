#!/usr/bin/env node
// P5 Next.js site/preview smoke test. Expects `website` to be built and
// prepared with staged WebVM assets (dist/webvm + v86/firmware).

import { spawn } from 'node:child_process';
import fs from 'node:fs/promises';
import http from 'node:http';
import path from 'node:path';
import { createRequire } from 'node:module';
import { pathToFileURL } from 'node:url';

function option(name, fallback) {
  const index = process.argv.indexOf(`--${name}`);
  if (index >= 0 && process.argv[index + 1]) return process.argv[index + 1];
  if (fallback !== undefined) return fallback;
  throw new Error(`missing --${name}`);
}
function flag(name) { return process.argv.includes(`--${name}`); }
function assert(condition, message) { if (!condition) throw new Error(message); }
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

const websiteDir = path.resolve(option('website-dir', path.resolve(import.meta.dirname, '../../website')));
const outDir = path.resolve(option('out-dir'));
const playwrightDir = path.resolve(option('playwright-dir'));
const chromiumPath = flag('chromium')
  ? path.resolve(process.argv[process.argv.indexOf('--chromium') + 1]) : undefined;
const timeout = Number(option('timeout', '180000'));
const port = Number(option('port', String(3300 + Math.floor(Math.random() * 400))));

await fs.mkdir(outDir, { recursive: true });
const require = createRequire(import.meta.url);
const playwrightEntry = require.resolve('playwright-core', { paths: [playwrightDir] });
const playwright = await import(pathToFileURL(playwrightEntry).href);
const chromium = playwright.chromium ?? playwright.default?.chromium;
if (!chromium) throw new Error('playwright-core did not export chromium');

const nextBin = path.join(websiteDir, 'node_modules', 'next', 'dist', 'bin', 'next');
const server = spawn(process.execPath, [nextBin, 'start', '-H', '127.0.0.1', '-p', String(port)], {
  cwd: websiteDir,
  env: { ...process.env, NODE_ENV: 'production', NEXT_TELEMETRY_DISABLED: '1' },
  stdio: ['ignore', 'pipe', 'pipe'],
});
let serverLog = '';
server.stdout.on('data', (chunk) => { serverLog += chunk.toString(); });
server.stderr.on('data', (chunk) => { serverLog += chunk.toString(); });
const base = `http://127.0.0.1:${port}`;

async function waitServer() {
  const deadline = Date.now() + 60000;
  while (Date.now() < deadline) {
    try {
      const response = await fetch(base + '/', { redirect: 'manual' });
      if (response.status === 200) return response;
    } catch {}
    if (server.exitCode !== null) throw new Error(`next start exited ${server.exitCode}: ${serverLog.slice(-1000)}`);
    await sleep(200);
  }
  throw new Error(`timed out waiting for next start: ${serverLog.slice(-1000)}`);
}

const browser = await chromium.launch({ headless: true, executablePath: chromiumPath });
const result = { mode: 'next-site', flags: {}, headers: {} };
let pageErrors = [];
let passed = false;
try {
  const initialResponse = await waitServer();
  const headers = initialResponse.headers;
  for (const [name, required] of [
    ['content-security-policy', ["frame-ancestors 'self'", "worker-src 'self' blob:", 'wasm-unsafe-eval']],
    ['cross-origin-opener-policy', ['same-origin']],
    ['x-content-type-options', ['nosniff']],
    ['referrer-policy', ['strict-origin-when-cross-origin']],
    ['permissions-policy', ['camera=()']],
  ]) {
    const value = headers.get(name) || '';
    assert(required.every((part) => value.includes(part)), `header ${name} missing ${required}: ${value}`);
    result.headers[name] = value;
  }
  const ancestors = headers.get('content-security-policy').split(';').map((part) => part.trim())
    .find((part) => part.startsWith('frame-ancestors '));
  assert(ancestors === "frame-ancestors 'self' https://lam.wiki https://www.lam.wiki",
    `unexpected framing allowlist: ${ancestors}`);
  assert(!headers.has('x-frame-options'), 'X-Frame-Options conflicts with the CSP framing allowlist');
  assert(!headers.get('x-powered-by'), 'x-powered-by header should be disabled');
  result.flags.securityHeaders = true;
  console.log('P5: production-like security headers present');

  const html = await (await fetch(base + '/')).text();
  const [en, zh, ja] = await Promise.all(['en', 'zh-CN', 'ja'].map(async (locale) =>
    JSON.parse(await fs.readFile(path.join(websiteDir, 'i18n', `${locale}.json`), 'utf8'))));
  assert(html.includes(en['hero.headline']) && html.includes(en['hero.accent']), 'SSR hero title missing');
  assert(html.includes('curl -fsSL https://raw.githubusercontent.com/immane/nxa/main/scripts/get.sh | sh'), 'install command missing from SSR');
  assert((html.match(/hreflang=/gi) || []).length >= 10, 'alternate hreflang links missing from SSR');
  assert(html.includes('maximum-scale=1') && html.includes('user-scalable=no'), 'viewport zoom lock missing from SSR');
  const options = [...html.matchAll(/<option[^>]*value="([^"]+)"/g)].map((match) => match[1]);
  for (const locale of ['en', 'zh-CN', 'zh-TW', 'ja', 'ko', 'de', 'fr', 'es', 'ru', 'pt-BR']) {
    assert(options.includes(locale), `language option ${locale} missing`);
  }
  result.flags.ssrAndAlternates = true;
  console.log('P5: SSR landing content, install command, alternates and ten locales present');

  const apiResponse = await fetch(base + '/api/health');
  assert(apiResponse.status === 404, `unexpected default proxy route /api/health -> ${apiResponse.status}`);
  result.flags.noDefaultProxy = true;

  const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, locale: 'en-US' });
  // The analytics script is supplied by the deployment platform, not next start.
  await context.route(`${base}/_vercel/insights/script.js`, (route) =>
    route.fulfill({ contentType: 'application/javascript', body: '' }));
  const page = await context.newPage();
  await page.addInitScript(() => {
    window.addEventListener('message', (event) => {
      if (event.source && event.source !== window && event.data?.__nxaPreview !== true) {
        event.stopImmediatePropagation();
      }
    }, true);
  });
  page.setDefaultTimeout(timeout);
  const requests = [];
  page.on('request', (request) => requests.push(request.url()));
  page.on('pageerror', (error) => pageErrors.push(error.stack || String(error)));
  page.on('console', (message) => { if (message.type() === 'error') pageErrors.push(message.text()); });
  await page.goto(base + '/', { waitUntil: 'domcontentloaded' });
  await page.waitForSelector('#hero-title');
  const desktopOverflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  assert(desktopOverflow <= 1, `desktop horizontal overflow ${desktopOverflow}`);
  await page.screenshot({ path: path.join(outDir, 'desktop.png'), fullPage: false });
  result.flags.responsiveDesktop = true;

  // Localization: URL locale, selector switch, localStorage persistence and ?lang= sync.
  await page.goto(base + '/?lang=zh-CN', { waitUntil: 'domcontentloaded' });
  await page.waitForFunction(() => document.documentElement.lang === 'zh-CN');
  await page.waitForFunction((title) => document.title === title, zh['meta.title']);
  const zhFeature = await page.locator('#features-title').textContent();
  assert(zhFeature === zh['features.title'], `zh body not translated: ${zhFeature}`);
  assert(await page.evaluate(() => localStorage.getItem('nxa.locale')) === 'zh-CN', 'URL locale not persisted');
  await page.locator('#lang-select').selectOption('ja');
  await page.waitForFunction(() => document.documentElement.lang === 'ja');
  await page.waitForFunction((title) => document.title === title, ja['meta.title']);
  assert(new URL(page.url()).searchParams.get('lang') === 'ja', `language URL not updated: ${page.url()}`);
  await page.goto(base + '/', { waitUntil: 'domcontentloaded' });
  await page.waitForFunction(() => document.documentElement.lang === 'ja');
  assert(await page.locator('#features-title').textContent() === ja['features.title'], 'saved locale did not survive navigation');
  await page.locator('#lang-select').selectOption('en');
  await page.waitForFunction(() => document.documentElement.lang === 'en');
  result.flags.localization = true;
  console.log('P5: localization, URL sync and saved preference passed');

  // Keyboard accessibility: tab clicks move focus into the panel and arrow keys do not switch tabs.
  await page.locator('#demo-tab-terminal').click();
  await page.waitForFunction(() => document.querySelector('#demo-tab-terminal')?.getAttribute('aria-selected') === 'true');
  await page.waitForFunction(() => document.querySelector('#demo-panel-terminal') === document.activeElement);
  await page.keyboard.press('ArrowRight');
  assert(await page.locator('#demo-tab-terminal').getAttribute('aria-selected') === 'true',
    'Arrow keys should not switch workspace tabs');
  await page.locator('#demo-tab-web').focus();
  await page.keyboard.press('ArrowRight');
  assert(await page.locator('#demo-tab-terminal').getAttribute('aria-selected') === 'true',
    'Focused workspace tabs should not switch with Arrow keys');
  await page.locator('#demo-tab-web').click();
  await page.waitForFunction(() => document.querySelector('#demo-panel-web') === document.activeElement);
  await page.goto(base + '/', { waitUntil: 'domcontentloaded' });
  await page.keyboard.press('Tab');
  const firstFocus = await page.evaluate(() => ({
    className: document.activeElement?.className || '',
    text: document.activeElement?.textContent || '',
  }));
  assert(firstFocus.className.includes('skip'), `first Tab focus not skip link: ${JSON.stringify(firstFocus)}`);
  result.flags.keyboardAccess = true;
  console.log('P5: keyboard tabs and skip-link focus passed');

  // Real WebVM demo under Next.js production server.
  const bootStarted = Date.now();
  await page.waitForFunction(() => document.querySelector('.vm-status')?.textContent?.trim() === 'guest ready', null, { timeout });
  result.demoFirstReadyMs = Date.now() - bootStarted;
  assert(result.demoFirstReadyMs < 20000, `demo first ready too slow: ${result.demoFirstReadyMs}`);
  assert(await page.locator('#demo-tab-web').getAttribute('aria-selected') === 'true', 'Web view is not selected by default');
  await page.waitForSelector('#demo-panel-web iframe.vm-web-frame', { timeout: 30000 });
  let frame = null;
  for (let attempt = 0; attempt < 80 && !frame; attempt += 1) {
    frame = page.frames().find((candidate) => candidate.url().includes('/nxa-web/index.html'));
    if (!frame) await sleep(100);
  }
  assert(frame, 'nxa Web iframe was not created');
  await frame.waitForFunction(() => document.querySelector('#connection-status')?.dataset.state === 'ok', null, { timeout: 30000 });
  assert(await frame.evaluate(() => document.documentElement.dataset.theme) === 'matrix', 'Matrix theme is not active');
  assert(await frame.locator('#message').isEnabled(), 'Web composer is disabled');
  console.log('P5: default Web view connected with Matrix theme');

  // Zoom is locked and wheel input inside vm-tab-panels never scrolls the page.
  const zoomLocked = await page.evaluate(() => {
    const wheel = new WheelEvent('wheel', { deltaY: -100, ctrlKey: true, cancelable: true, bubbles: true });
    const key = new KeyboardEvent('keydown', { key: '+', ctrlKey: true, cancelable: true, bubbles: true });
    document.body.dispatchEvent(wheel);
    document.body.dispatchEvent(key);
    return wheel.defaultPrevented && key.defaultPrevented;
  });
  assert(zoomLocked, 'page zoom wheel/key gestures were not blocked');
  await page.evaluate(() => {
    document.documentElement.style.scrollBehavior = 'auto';
    const rect = document.querySelector('.vm-workspace').getBoundingClientRect();
    window.scrollTo({ top: Math.max(0, window.scrollY + rect.top - 90), behavior: 'instant' });
  });
  const webPanels = await page.locator('.vm-tab-panels').boundingBox();
  const beforeWebWheel = await page.evaluate(() => window.scrollY);
  await page.mouse.move(webPanels.x + webPanels.width / 2, webPanels.y + webPanels.height / 2);
  for (const delta of [500, -500, 500]) {
    await page.mouse.wheel(0, delta);
    await sleep(100);
  }
  assert(await page.evaluate(() => window.scrollY) === beforeWebWheel, 'wheel inside Web vm-tab-panels scrolled the page');
  result.flags.wheelContainment = true;
  console.log('P5: zoom lock and inner wheel containment passed');

  // Settings dialog scrolls its content from both the content area and non-scrollable chrome.
  await frame.locator('#open-settings').click();
  await frame.waitForSelector('#settings[open]');
  await frame.locator('[data-settings-section="theme-panel"]').click();
  await frame.waitForFunction(() => !document.querySelector('#theme-panel')?.hidden);
  const webFrameBox = await page.locator('#demo-panel-web iframe.vm-web-frame').boundingBox();
  const framePoint = async (selector) => {
    const point = await frame.evaluate((sel) => {
      const rect = document.querySelector(sel).getBoundingClientRect();
      return { x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 };
    }, selector);
    return { x: webFrameBox.x + point.x, y: webFrameBox.y + point.y };
  };
  const settingsContentPoint = await framePoint('.settings-content');
  await page.mouse.move(settingsContentPoint.x, settingsContentPoint.y);
  const beforeSettingsScroll = await frame.evaluate(() => document.querySelector('.settings-content').scrollTop);
  await page.mouse.wheel(0, 240);
  await sleep(150);
  const afterContentScroll = await frame.evaluate(() => document.querySelector('.settings-content').scrollTop);
  assert(afterContentScroll > beforeSettingsScroll, `wheel in settings content did not scroll (${beforeSettingsScroll} -> ${afterContentScroll})`);
  const dialogHeadingPoint = await framePoint('#settings > .dialog-heading');
  await page.mouse.move(dialogHeadingPoint.x, dialogHeadingPoint.y);
  await page.mouse.wheel(0, 240);
  await sleep(150);
  const afterHeadingScroll = await frame.evaluate(() => document.querySelector('.settings-content').scrollTop);
  assert(afterHeadingScroll > afterContentScroll, `wheel over settings dialog chrome did not scroll content (${afterContentScroll} -> ${afterHeadingScroll})`);
  const pointInSettings = async (selector) => {
    await frame.evaluate((sel) => {
      const content = document.querySelector('.settings-content');
      const target = document.querySelector(sel);
      const contentRect = content.getBoundingClientRect();
      const targetRect = target.getBoundingClientRect();
      content.scrollTop += targetRect.top - contentRect.top - 120;
    }, selector);
    return framePoint(selector);
  };
  const themePreviewPoint = await pointInSettings('.theme-preview');
  const beforeThemePreview = await frame.evaluate(() => document.querySelector('.settings-content').scrollTop);
  await page.mouse.move(themePreviewPoint.x, themePreviewPoint.y);
  await page.mouse.wheel(0, 120);
  await sleep(120);
  const afterThemePreview = await frame.evaluate(() => document.querySelector('.settings-content').scrollTop);
  assert(afterThemePreview > beforeThemePreview, `wheel over theme preview did not scroll settings (${beforeThemePreview} -> ${afterThemePreview})`);
  const backgroundPreviewPoint = await pointInSettings('.background-preview');
  const beforeBackgroundPreview = await frame.evaluate(() => document.querySelector('.settings-content').scrollTop);
  await page.mouse.move(backgroundPreviewPoint.x, backgroundPreviewPoint.y);
  await page.mouse.wheel(0, -120);
  await sleep(120);
  const afterBackgroundPreview = await frame.evaluate(() => document.querySelector('.settings-content').scrollTop);
  assert(afterBackgroundPreview < beforeBackgroundPreview, `wheel over background preview did not scroll settings (${beforeBackgroundPreview} -> ${afterBackgroundPreview})`);
  assert(await page.evaluate(() => window.scrollY) === beforeWebWheel, 'settings dialog scrolling scrolled the page');
  await frame.locator('#close-settings').click();
  await frame.waitForFunction(() => !document.querySelector('#settings[open]'));
  result.flags.settingsScroll = true;
  console.log('P5: settings dialog content scrolling passed');

  await page.locator('#demo-tab-terminal').click();
  await page.waitForSelector('#demo-panel-terminal .xterm', { timeout: 30000 });
  await page.waitForFunction(() => document.activeElement?.matches('#demo-panel-terminal textarea.xterm-helper-textarea'));
  await page.waitForFunction(() => document.querySelector('#demo-panel-terminal .xterm-rows')?.textContent?.includes('Connect a provider'));
  await page.keyboard.press('Escape');
  await page.waitForFunction(() => document.querySelector('#demo-panel-terminal .xterm-rows')?.textContent?.includes('composer'));
  await page.evaluate(() => {
    const rect = document.querySelector('.vm-workspace').getBoundingClientRect();
    window.scrollTo({ top: Math.max(0, window.scrollY + rect.top - 90), behavior: 'instant' });
  });
  const termPanels = await page.locator('.vm-tab-panels').boundingBox();
  const beforeTermWheel = await page.evaluate(() => window.scrollY);
  await page.mouse.move(termPanels.x + termPanels.width / 2, termPanels.y + termPanels.height / 2);
  for (const delta of [500, -500, 500]) {
    await page.mouse.wheel(0, delta);
    await sleep(100);
  }
  assert(await page.evaluate(() => window.scrollY) === beforeTermWheel, 'wheel inside Terminal vm-tab-panels scrolled the page');

  // Shell view command through the real xterm/PTY/browser Worker path.
  await page.locator('#demo-tab-shell').click();
  await page.waitForSelector('#demo-panel-shell .xterm', { timeout: 30000 });
  await page.locator('#demo-panel-shell .vm-terminal').click();
  await sleep(300);
  const rules = await fs.readFile(path.join(websiteDir, 'demo', 'workspace-instructions.md'));
  const rulesHash = Buffer.from(await crypto.subtle.digest('SHA-256', rules)).toString('hex');
  await page.keyboard.insertText(
    `sha256sum /workspace/AGENTS.md && echo custom-rule >> /workspace/AGENTS.md && echo __P5_SHELL_''DONE__`,
  );
  await page.keyboard.press('Enter');
  let shellText = '';
  for (let attempt = 0; attempt < 80; attempt += 1) {
    shellText = await page.evaluate(() => {
      const host = document.querySelector('#demo-panel-shell .vm-terminal');
      const term = host?.__xterm;
      if (!term) return '';
      let out = '';
      for (let index = 0; index < term.buffer.active.length; index += 1) out += `${term.buffer.active.getLine(index)?.translateToString(true) || ''}\n`;
      return out;
    });
    if (shellText.includes('__P5_SHELL_DONE__')) break;
    await sleep(150);
  }
  assert(shellText.replace(/\s/g, '').includes(rulesHash) && shellText.includes('__P5_SHELL_DONE__'),
    `guest workspace instructions differ from website source: ${shellText.slice(-600)}`);
  result.flags.shellView = true;
  console.log('P5: xterm Shell view executed a real guest command');

  // Save button creates a checkpoint generation.
  await page.getByRole('button', { name: 'Save', exact: true }).click();
  await page.waitForFunction(() => document.querySelector('#vm-save-status')?.textContent?.startsWith('Saved · '), null, { timeout: 30000 });
  result.flags.saveButton = true;

  // Trusted nxa Web client in the Web view talks to the guest server via the parent bridge.
  await page.locator('#demo-tab-web').click();
  await page.waitForSelector('#demo-panel-web iframe.vm-web-frame', { timeout: 30000 });
  assert(frame, 'nxa Web iframe was not created');
  await frame.waitForFunction(() => document.querySelector('#connection-status')?.dataset.state === 'ok', null, { timeout: 30000 });
  const webWelcome = await frame.locator('#welcome-title').textContent();
  assert(webWelcome && webWelcome.length > 0, 'nxa Web client welcome did not render');
  result.flags.webView = true;
  console.log('P5: trusted nxa Web iframe connected to the guest server');

  // Fullscreen toggle and keyboard exit.
  await page.getByRole('button', { name: 'Fullscreen', exact: true }).click();
  await page.waitForFunction(() => Boolean(document.fullscreenElement), null, { timeout: 5000 }).catch(() => {});
  const fullscreenOn = await page.evaluate(() => Boolean(document.fullscreenElement));
  await page.keyboard.press('Escape');
  await sleep(200);
  const fullscreenOff = await page.evaluate(() => !document.fullscreenElement);
  result.flags.fullscreen = fullscreenOn && fullscreenOff;

  // Reload restores the saved/initial checkpoint instead of fresh boot.
  const reloadStarted = Date.now();
  await page.reload({ waitUntil: 'domcontentloaded' });
  await page.waitForFunction(() => document.querySelector('.vm-status')?.textContent?.trim() === 'guest ready', null, { timeout });
  result.demoReloadReadyMs = Date.now() - reloadStarted;
  assert(result.demoReloadReadyMs < result.demoFirstReadyMs, `reload was not faster than first boot (${result.demoReloadReadyMs} vs ${result.demoFirstReadyMs})`);
  result.flags.reloadRestore = true;
  // The guest retains its previous frame; a fresh xterm needs the whole TUI painted again.
  await page.waitForFunction(() => document.querySelector('#demo-panel-terminal .xterm-rows')?.textContent?.includes('composer'), null, { timeout: 10000 });
  await page.locator('#demo-tab-terminal').click();
  await page.evaluate(() => {
    const term = document.querySelector('#demo-panel-terminal .vm-terminal').__xterm;
    if (term.buffer.active.type !== 'alternate') throw new Error('restored TUI has terminal scrollback');
    window.tuiInput = [];
    window.tuiListener = term.onData(data => window.tuiInput.push(data));
  });
  await page.locator('#demo-panel-terminal .xterm-screen').click();
  await page.mouse.wheel(0, -100);
  await page.waitForFunction(() => window.tuiInput.some(data => data.startsWith('\x1b[<0;'))
    && window.tuiInput.some(data => data.startsWith('\x1b[<64;')), null, { timeout: 5000 });
  await page.evaluate(() => {
    window.tuiListener.dispose();
    delete window.tuiListener;
    delete window.tuiInput;
  });
  await page.locator('#demo-tab-web').click();
  await page.waitForFunction(() => {
    const shell = document.querySelector('#demo-panel-web iframe')?.contentDocument;
    return shell?.querySelector('#connection-status')?.dataset.state === 'ok'
      && shell.querySelector('#message')?.disabled === false;
  }, null, { timeout: 45000 });
  console.log(`P5: reload restored guest in ${result.demoReloadReadyMs} ms (first boot ${result.demoFirstReadyMs} ms)`);

  // Browser tab previews fixed guest loopback HTTP ports in an opaque sandboxed iframe.
  await page.locator('#demo-tab-browser').click();
  const browserPanel = page.locator('#demo-panel-browser');
  await page.waitForSelector('#demo-panel-browser iframe.vm-browser-frame', { timeout: 30000 });
  const addressInput = browserPanel.locator('.vm-browser-bar input');
  assert(await addressInput.inputValue() === 'http://localhost:8000/',
    'Browser preview did not default to http://localhost:8000/');
  const refreshButton = browserPanel.locator('button.vm-browser-refresh');
  assert(await refreshButton.getAttribute('aria-label') === 'Refresh',
    'Browser preview is missing its refresh button');
  assert(await browserPanel.locator('iframe.vm-browser-frame').getAttribute('sandbox') === 'allow-scripts allow-forms',
    'Unexpected Browser preview sandbox permissions');
  let previewFrame = null;
  for (let attempt = 0; attempt < 80 && !previewFrame; attempt += 1) {
    for (const candidate of page.frames()) {
      if (candidate === page.mainFrame()) continue;
      try {
        if (await candidate.evaluate(() => document.querySelector('h1')?.textContent === 'nxa guest preview is ready')) {
          previewFrame = candidate;
          break;
        }
      } catch {}
    }
    if (!previewFrame) await sleep(100);
  }
  assert(previewFrame, 'Browser preview did not render the empty-site welcome page');
  const previewState = await previewFrame.evaluate(() => ({
    origin: window.origin,
    csp: document.querySelector('meta[http-equiv="Content-Security-Policy"]')?.content || '',
  }));
  assert(previewState.origin === 'null', `Browser preview iframe is not opaque-origin: ${previewState.origin}`);
  assert(previewState.csp.includes("default-src 'none'") && previewState.csp.includes("connect-src 'none'")
    && previewState.csp.includes("form-action 'none'"),
    `Browser preview CSP missing restrictions: ${previewState.csp}`);
  result.flags.browserView = true;
  console.log('P5: Browser tab previewed guest HTTP in an opaque sandboxed iframe');

  // Noclobber makes this fail if the image's placeholder still occupies the entry path.
  await page.locator('#demo-tab-shell').click();
  // The restored shell must redraw its prompt before any keyboard input.
  await page.waitForFunction(() => document.querySelector('#demo-panel-shell .xterm-rows')?.textContent?.includes('/workspace $'), null, { timeout: 10000 });
  await page.locator('#demo-panel-shell .vm-terminal').click();
  await page.keyboard.insertText(`tail -n 1 /workspace/AGENTS.md | grep -qx custom-rule && echo RULE_''RESTORED`);
  await page.keyboard.press('Enter');
  await page.waitForFunction(() => document.querySelector('#demo-panel-shell .xterm-rows')?.textContent?.includes('RULE_RESTORED'), null, { timeout: 10000 });
  result.flags.workspaceInstructions = true;
  console.log('P5: website instructions installed on boot and custom rules preserved on restore');
  const clock = `<h1 id="clock"></h1><button>Night</button><script>
    const face = document.querySelector("#clock");
    document.body.className = localStorage.getItem("theme") || "day";
    sessionStorage.theme = "session";
    document.querySelector("button").onclick = () => {
      localStorage.setItem("theme", "night");
      document.body.className = localStorage.theme;
    };
    function tick() { face.textContent = new Date().toISOString().slice(11, 19); }
    tick(); setInterval(tick, 1000);
  </script>`.replace(/\s+/g, ' ');
  const endpoint = `if (web.request.method === "POST") {
    web.redirect("/form.qjs?action=" + encodeURIComponent(web.form.action), 303);
  } else if (web.query.action === "save") web.html("<h1>Saved</h1>");
  else web.text("Unexpected action", 400);`.replace(/\s+/g, ' ');
  await page.keyboard.insertText(`(set -C; echo '${endpoint}' > /workspace/site/form.qjs && echo '${clock}' > /workspace/site/index.html) && echo CLOCK_''CREATED`);
  await page.keyboard.press('Enter');
  await page.waitForFunction(() => document.querySelector('#demo-panel-shell .xterm-rows')?.textContent?.includes('CLOCK_CREATED'), null, { timeout: 10000 });
  await page.locator('#demo-tab-browser').click();
  await refreshButton.click();
  const preview = page.frameLocator('#demo-panel-browser iframe.vm-browser-frame');
  await preview.locator('#clock').waitFor({ timeout: 15000 });
  const first = await preview.locator('#clock').textContent();
  assert(/^\d\d:\d\d:\d\d$/.test(first), 'clock did not initialize');
  await preview.locator('button').click();
  assert(await preview.locator('body').getAttribute('class') === 'night', 'night mode failed');
  await preview.locator('#clock').evaluate(() => {
    if (sessionStorage.getItem('theme') !== 'session') throw new Error('preview stores are not isolated');
    if (localStorage.getItem('nxa.locale') !== null) throw new Error('host storage exposed in preview');
  });
  await preview.getByText(first, { exact: true }).waitFor({ state: 'hidden', timeout: 5000 });
  const second = await preview.locator('#clock').textContent();
  assert(second !== first && /^\d\d:\d\d:\d\d$/.test(second), 'clock did not tick');
  result.flags.clock = true;
  console.log('P5: created the entry page and verified clock ticks and night mode');

  await preview.locator('body').evaluate((body) => {
    body.insertAdjacentHTML('beforeend', `<form action="/wrong" method="get">
      <button name="action" value="cancel">Cancel</button>
      <button name="action" value="save" formmethod="post" formaction="/form.qjs">Save</button>
    </form>`);
  });
  await preview.getByText('Save', { exact: true }).click();
  await preview.getByText('Saved', { exact: true }).waitFor({ timeout: 15000 });
  assert(await addressInput.inputValue() === 'http://localhost:8000/form.qjs?action=save',
    'Preview address did not follow the submitted button and CGI redirect');
  await preview.locator('h1').evaluate((heading) => { heading.textContent = 'before refresh'; });
  await refreshButton.click();
  await preview.getByText('Saved', { exact: true }).waitFor({ timeout: 15000 });
  console.log('P5: QuickJS form submitter, redirect and refresh passed');

  // No default server proxy: all requests observed by the page are same-origin.
  const origin = new URL(base).origin;
  const foreign = requests.filter((url) => {
    try { return new URL(url).origin !== origin; } catch { return true; }
  });
  assert(foreign.length === 0, `non-same-origin requests in demo: ${JSON.stringify(foreign.slice(0, 5))}`);
  result.requests = { total: requests.length, foreign: 0 };
  result.flags.noExternalRequests = true;

  // Mobile responsive check in a fresh context.
  const mobileContext = await browser.newContext({ viewport: { width: 390, height: 844 }, isMobile: true, deviceScaleFactor: 1 });
  const mobile = await mobileContext.newPage();
  await mobile.goto(base + '/', { waitUntil: 'domcontentloaded' });
  await mobile.waitForSelector('#hero-title');
  const mobileOverflow = await mobile.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  assert(mobileOverflow <= 1, `mobile horizontal overflow ${mobileOverflow}`);
  await mobile.screenshot({ path: path.join(outDir, 'mobile.png'), fullPage: false });
  await mobileContext.close();
  result.flags.responsiveMobile = true;
  console.log('P5: mobile viewport has no horizontal overflow');

  assert(pageErrors.length === 0, `browser errors: ${JSON.stringify(pageErrors.slice(0, 5))}`);
  result.totalMs = Date.now() - bootStarted;
  await fs.writeFile(path.join(outDir, 'result.json'), JSON.stringify(result, null, 2));
  console.log('P5 Next.js site smoke passed');
  passed = true;
} catch (error) {
  result.pageErrors = pageErrors.slice(0, 10);
  result.serverLog = serverLog.slice(-2000);
  await fs.writeFile(path.join(outDir, 'failure.txt'), `${error.stack}\n${JSON.stringify(result, null, 2)}\n`);
  console.error('FAIL:', error.message);
  if (pageErrors.length) console.error('browser errors:', pageErrors.slice(0, 5));
} finally {
  await browser.close().catch(() => {});
  try { server.kill('SIGTERM'); } catch {}
  await sleep(100);
  server.kill('SIGKILL');
}
process.exit(passed ? 0 : 1);
