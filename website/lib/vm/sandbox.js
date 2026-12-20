// Isolated presentation of untrusted guest-port responses. Guest HTML/JS is
// never inserted into the host page DOM and never runs in the host origin.

export const ISOLATED_CSP = [
  "default-src 'none'",
  "script-src 'unsafe-inline'",
  "style-src 'unsafe-inline'",
  "img-src data: blob:",
  "font-src data:",
  "connect-src 'none'",
  "frame-src 'none'",
  "form-action 'none'",
  "base-uri 'none'",
].join('; ');

function header(headers, name) {
  if (!headers || typeof headers !== 'object') return '';
  const lower = name.toLowerCase();
  for (const [key, value] of Object.entries(headers)) {
    if (key.toLowerCase() === lower) return typeof value === 'string' ? value : String(value ?? '');
  }
  return '';
}

export function isFramingBlocked(headers) {
  const xFrameOptions = header(headers, 'x-frame-options').trim();
  if (xFrameOptions.length > 0) return true;
  const csp = header(headers, 'content-security-policy');
  return /(?:^|;)\s*frame-ancestors\b/i.test(csp);
}

export function prepareIsolatedHtml(html) {
  const parser = new DOMParser();
  const documentNode = parser.parseFromString(html, 'text/html');
  const root = documentNode.documentElement;
  let head = documentNode.head;
  if (!head) {
    head = documentNode.createElement('head');
    root.insertBefore(head, root.firstChild);
  }
  for (const element of documentNode.querySelectorAll('meta[http-equiv]')) {
    const equiv = (element.getAttribute('http-equiv') || '').toLowerCase();
    if (equiv === 'refresh') element.remove();
  }
  for (const element of documentNode.querySelectorAll('base')) element.remove();
  const meta = documentNode.createElement('meta');
  meta.setAttribute('http-equiv', 'Content-Security-Policy');
  meta.setAttribute('content', ISOLATED_CSP);
  head.prepend(meta);
  return `<!doctype html>\n${root.outerHTML}`;
}

function notice(container, className, text) {
  const element = container.ownerDocument.createElement('div');
  element.className = `guest-notice ${className}`;
  element.textContent = text;
  container.replaceChildren(element);
  return element;
}

/**
 * Render a guest-port response safely inside `container`.
 * HTML is only shown in a sandboxed iframe (allow-scripts, opaque origin) and
 * responses that carry native framing protections (X-Frame-Options or CSP
 * frame-ancestors, including the nxa server) are refused rather than weakened.
 * @param {HTMLElement} container
 * @param {{status:number, headers:Record<string,string>, body:Uint8Array|string}} response
 * @param {{title?:string}} [options]
 */
export function renderGuestResponse(container, response, { title = 'Guest port preview' } = {}) {
  if (!container) throw new TypeError('container is required');
  if (!response || typeof response !== 'object') throw new TypeError('response is required');
  const headers = response.headers ?? {};
  const status = response.status ?? 0;
  const body = response.body instanceof Uint8Array
    ? response.body
    : new TextEncoder().encode(String(response.body ?? ''));
  const contentType = header(headers, 'content-type').toLowerCase();
  const isHtml = contentType.includes('text/html') || contentType.includes('application/xhtml+xml');
  if (isHtml && isFramingBlocked(headers)) {
    notice(
      container,
      'guest-blocked',
      'This response forbids framing via X-Frame-Options or Content-Security-Policy frame-ancestors. Native guest security headers are preserved; use the dedicated nxa Web shell for the trusted client instead.',
    );
    return { rendered: false, blocked: true };
  }
  if (isHtml) {
    if (status < 200 || status >= 300) {
      notice(container, 'guest-error', `Guest HTML response status ${status} was not rendered.`);
      return { rendered: false, blocked: false, status };
    }
    const html = new TextDecoder().decode(body);
    const iframe = container.ownerDocument.createElement('iframe');
    iframe.id = 'guest-frame';
    iframe.className = 'guest-frame';
    iframe.title = title;
    iframe.setAttribute('sandbox', 'allow-scripts');
    iframe.setAttribute('referrerpolicy', 'no-referrer');
    iframe.srcdoc = prepareIsolatedHtml(html);
    container.replaceChildren(iframe);
    return { rendered: true, blocked: false, frame: iframe };
  }
  const documentNode = container.ownerDocument;
  const wrapper = documentNode.createElement('div');
  wrapper.className = 'guest-text';
  const meta = documentNode.createElement('div');
  meta.className = 'guest-meta';
  meta.textContent = `HTTP ${status} · ${contentType || 'application/octet-stream'} · ${body.length} bytes`;
  wrapper.append(meta);
  if (contentType.includes('text/plain') || contentType.includes('application/json') || contentType.includes('text/css')) {
    const pre = documentNode.createElement('pre');
    pre.textContent = new TextDecoder().decode(body);
    wrapper.append(pre);
  } else {
    const placeholder = documentNode.createElement('p');
    placeholder.textContent = 'Binary response is not rendered in the isolated preview.';
    wrapper.append(placeholder);
  }
  container.replaceChildren(wrapper);
  return { rendered: false, blocked: false, status };
}
