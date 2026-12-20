import { createGuestVmClient } from '../lib/vm/client.js';
import { renderGuestResponse } from '../lib/vm/sandbox.js';

const params = new URLSearchParams(window.location.search);
const configUrl = params.get('config') || '/webvm/config.json';
const testMode = params.get('test') === '1';
const statusElement = document.getElementById('status');
const metaElement = document.getElementById('response-meta');
const outputElement = document.getElementById('output');
const form = document.getElementById('load-form');
const portInput = document.getElementById('port');
const pathInput = document.getElementById('path');
if (params.has('port')) portInput.value = params.get('port') || '';
if (params.has('path')) pathInput.value = params.get('path') || '/';

let client = null;
let lastRender = null;
let bootFailed = false;

function setStatus(text, state = '') {
  statusElement.textContent = text;
  statusElement.dataset.state = state;
}

function describeStatus(entry) {
  if (entry.state === 'booting') return 'booting Linux…';
  if (entry.state === 'installing') return 'installing nxa over the private channel…';
  if (entry.state === 'ready') return 'guest ready';
  if (entry.state === 'error') return `VM error: ${entry.message || 'unknown error'}`;
  return entry.state;
}

async function load(path, port) {
  if (!client) throw new Error('VM client is not ready');
  if (!path.startsWith('/')) throw new Error('path must start with /');
  setStatus('requesting guest response…');
  metaElement.textContent = '';
  outputElement.replaceChildren();
  const request = { method: 'GET', path, headers: { Accept: 'text/html,application/json,text/plain,*/*' } };
  if (port !== null && port !== undefined) request.port = port;
  try {
    const response = await client.request(request);
    const contentType = response.headers['content-type'] || '';
    metaElement.textContent = `HTTP ${response.status} · ${contentType || 'unknown type'} · ${response.body.length} bytes`
      + (port ? ` · 127.0.0.1:${port}` : ' · managed nxa server');
    lastRender = renderGuestResponse(outputElement, response, { title: port ? `Guest port ${port}` : 'nxa Web response' });
    setStatus(lastRender.blocked ? 'response blocked by native framing headers' : 'response rendered in isolated frame', 'ready');
    return response;
  } catch (error) {
    lastRender = null;
    metaElement.textContent = '';
    const notice = document.createElement('div');
    notice.className = 'guest-notice guest-error';
    notice.textContent = `Request failed: ${error instanceof Error ? error.message : String(error)}`;
    outputElement.replaceChildren(notice);
    setStatus('request failed', 'error');
    throw error;
  }
}

form.addEventListener('submit', (event) => {
  event.preventDefault();
  const portValue = portInput.value.trim();
  const port = portValue === '' ? null : Number(portValue);
  load(pathInput.value.trim() || '/', Number.isInteger(port) ? port : null).catch(() => {});
});

async function drainCancelled(stream) {
  await stream.cancel();
  for (;;) {
    const chunk = await stream.read();
    if (chunk === null) break;
  }
}

async function boot() {
  setStatus('loading VM config…');
  const response = await fetch(configUrl, { cache: 'no-store' });
  if (!response.ok) throw new Error(`config download failed: HTTP ${response.status}`);
  const config = await response.json();
  client = await createGuestVmClient({
    config,
    onStatus: (entry) => setStatus(describeStatus(entry), entry.state),
  });
  if (testMode) {
    window.__nxaDemo = {
      configGeneration: client.config.generation,
      client,
      waitReady: (timeoutMs = 120000) => client.waitReady(timeoutMs),
      async request(request) {
        const result = await client.request(request);
        return {
          status: result.status,
          headers: result.headers,
          bodyLength: result.body.length,
          bodyText: new TextDecoder().decode(result.body),
        };
      },
      async streamSummary(request, { cancelAfterFirst = false } = {}) {
        const stream = await client.openStream(request);
        const chunks = [];
        let cancelledOnce = false;
        for (;;) {
          const chunk = await stream.read();
          if (chunk === null) break;
          chunks.push(chunk);
          if (cancelAfterFirst && !cancelledOnce) {
            cancelledOnce = true;
            await stream.cancel();
          }
        }
        const total = chunks.reduce((count, chunk) => count + chunk.length, 0);
        const joined = new Uint8Array(total);
        let offset = 0;
        for (const chunk of chunks) {
          joined.set(chunk, offset);
          offset += chunk.length;
        }
        return {
          status: stream.status,
          headers: stream.headers,
          cancelled: stream.cancelled,
          text: new TextDecoder().decode(joined),
        };
      },
      async concurrentHoldTest(port) {
        const streams = [];
        try {
          for (let index = 0; index < 4; index += 1) {
            streams.push(await client.openStream({ port, method: 'GET', path: '/hold' }));
          }
          let fifthError = '';
          try {
            await client.request({ port, method: 'GET', path: '/hello' });
          } catch (error) {
            fifthError = error instanceof Error ? error.message : String(error);
          }
          await drainCancelled(streams[0]);
          const after = await client.request({ port, method: 'GET', path: '/hello' });
          return {
            opened: streams.length,
            fifthError,
            afterStatus: after.status,
            afterText: new TextDecoder().decode(after.body),
          };
        } finally {
          for (const stream of streams) {
            try {
              await drainCancelled(stream);
            } catch {}
          }
        }
      },
      async renderPath(port, path) {
        await load(path, port);
        return {
          rendered: lastRender?.rendered ?? false,
          blocked: lastRender?.blocked ?? false,
          status: lastRender?.status ?? 0,
        };
      },
    };
  }
  await client.waitReady(120000);
  setStatus('guest ready', 'ready');
  if (params.has('path') && !testMode) {
    const queryPort = params.get('port');
    await load(params.get('path') || '/', queryPort ? Number(queryPort) : null).catch(() => {});
  }
  if (testMode && params.has('path')) {
    const queryPort = params.get('port');
    await load(params.get('path') || '/', queryPort ? Number(queryPort) : null).catch(() => {});
  }
}

boot().catch((error) => {
  bootFailed = true;
  setStatus(`VM error: ${error instanceof Error ? error.message : String(error)}`, 'error');
  if (testMode) window.__nxaDemoBootError = error instanceof Error ? error.message : String(error);
});

if (testMode) {
  window.__nxaDemoBootPromise = new Promise((resolve) => {
    const timer = setInterval(() => {
      if (window.__nxaDemo || bootFailed) {
        clearInterval(timer);
        resolve({ failed: bootFailed, error: window.__nxaDemoBootError || null });
      }
    }, 50);
  });
}
