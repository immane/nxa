// Dedicated trusted-shell transport for the embedded nxa Web client.
// The guest nxa server remains protected by its native headers; all same-origin
// API fetch calls are forwarded to the parent page's VM Worker over
// postMessage. Only the copied trusted demo shell is framed by the site.
(() => {
  "use strict";

  // Decline until the parent binds its modal on frame load.
  window.nxaConfirm = () => false;

  const DUMMY_TOKEN = "0".repeat(64);
  try {
    const existing = window.localStorage.getItem("nxa.server-token");
    if (!existing || !/^[a-f0-9]{64}$/i.test(existing)) {
      window.localStorage.setItem("nxa.server-token", DUMMY_TOKEN);
    }
    const savedTheme = window.localStorage.getItem("nxa.theme");
    if (!savedTheme || (savedTheme === "ink" && !window.localStorage.getItem("nxa.theme.explicit"))) {
      window.localStorage.setItem("nxa.theme", "matrix");
    }
  } catch {
    // Storage blocked: the app can still use the injected parent transport.
  }

  const nativeFetch = window.fetch.bind(window);
  const pending = new Map();
  let nextId = 1;

  const { port1, port2 } = new MessageChannel();
  // The same-origin parent claims this port on iframe load. Requests made
  // before then stay queued until the parent installs its message handler.
  window.nxaWebPort = port2;
  const post = (message) => port1.postMessage(message);

  // Let the embedding page show a loading state until the client connects.
  let lastConnectionState = "";
  const reportConnection = () => {
    const status = document.getElementById("connection-status");
    const state = status?.dataset.state || "";
    if (!state || state === lastConnectionState) return;
    lastConnectionState = state;
    post({ type: "nxa-web-connection", state });
  };
  const watchConnection = () => {
    const status = document.getElementById("connection-status");
    if (!status) return;
    new MutationObserver(reportConnection).observe(status, {
      attributes: true,
      attributeFilter: ["data-state"],
    });
    reportConnection();
  };
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", watchConnection, { once: true });
  } else {
    watchConnection();
  }

  const abortEntry = (id, entry) => {
    if (entry.aborted || entry.ended) return;
    entry.aborted = true;
    entry.ended = true;
    pending.delete(id);
    post({ type: "nxa-web-abort", id });
    try {
      entry.streamController?.error(new DOMException("The operation was aborted.", "AbortError"));
    } catch {}
    entry.reject?.(new DOMException("The operation was aborted.", "AbortError"));
  };

  port1.onmessage = (event) => {
    const message = event.data;
    if (!message || typeof message !== "object") return;
    const entry = pending.get(message.id);
    if (!entry) return;
    if (message.type === "nxa-web-response") {
      if (entry.aborted) return;
      const headers = new Headers();
      for (const [name, value] of Object.entries(message.headers || {})) {
        if (["content-length", "transfer-encoding", "connection", "content-encoding"].includes(name.toLowerCase())) continue;
        headers.set(name, value);
      }
      const status = Number.isInteger(message.status) ? message.status : 500;
      entry.responded = true;
      if (status === 204 || status === 205 || status === 304) {
        entry.ended = true;
        pending.delete(message.id);
        try { entry.streamController.close(); } catch {}
        entry.resolve(new Response(null, { status, headers }));
      } else {
        try {
          entry.resolve(new Response(entry.stream, { status, headers }));
        } catch (error) {
          entry.ended = true;
          pending.delete(message.id);
          entry.reject(error);
        }
      }
    } else if (message.type === "nxa-web-chunk") {
      if (entry.aborted || entry.ended) return;
      const data = message.data instanceof Uint8Array
        ? message.data
        : message.data instanceof ArrayBuffer
          ? new Uint8Array(message.data)
          : new Uint8Array(message.data || []);
      try { entry.streamController.enqueue(data); } catch {}
    } else if (message.type === "nxa-web-end") {
      if (entry.aborted || entry.ended) return;
      entry.ended = true;
      pending.delete(message.id);
      try { entry.streamController.close(); } catch {}
    } else if (message.type === "nxa-web-error") {
      if (entry.aborted || entry.ended) return;
      entry.ended = true;
      pending.delete(message.id);
      const error = new Error(message.message || "guest bridge request failed");
      if (!entry.responded) entry.reject(error);
      else {
        try { entry.streamController.error(error); } catch {}
      }
    }
  };

  window.fetch = async (input, init = {}) => {
    const request = input instanceof Request ? input : new Request(input, init);
    const url = new URL(request.url, window.location.href);
    if (url.origin !== window.location.origin
        || url.pathname.startsWith("/nxa-web/")
        || url.pathname.startsWith("/_next/")) {
      return nativeFetch(input, init);
    }
    const id = nextId++;
    let resolveOuter;
    let rejectOuter;
    const outerPromise = new Promise((resolve, reject) => {
      resolveOuter = resolve;
      rejectOuter = reject;
    });
    let streamController;
    const stream = new ReadableStream({
      start(controller) { streamController = controller; },
      cancel() {
        const active = pending.get(id);
        if (active) abortEntry(id, active);
      },
    });
    const signal = init.signal || request.signal;
    const entry = {
      resolve: resolveOuter,
      reject: rejectOuter,
      stream,
      streamController,
      aborted: false,
      ended: false,
      responded: false,
    };
    pending.set(id, entry);
    const onAbort = () => abortEntry(id, entry);
    if (signal) {
      if (signal.aborted) {
        onAbort();
        return outerPromise;
      }
      signal.addEventListener("abort", onAbort, { once: true });
    }
    try {
      const body = request.method === "GET" || request.method === "HEAD"
        ? null
        : new Uint8Array(await request.arrayBuffer());
      const headers = {};
      request.headers.forEach((value, name) => { headers[name] = value; });
      post({
        type: "nxa-web-fetch",
        id,
        method: request.method,
        path: url.pathname + url.search,
        headers,
        body: body && body.byteLength > 0 ? body : null,
      });
    } catch (error) {
      entry.ended = true;
      pending.delete(id);
      entry.reject(error);
    }
    return outerPromise;
  };
})();
