import { PREVIEW_CSP } from "./preview.js";

// Only the opaque-origin layer interprets generated code. Keep source out of
// the HTML parser, including closing tags embedded in JS strings or CSS.
export function layerDocument(css, js) {
  const source = JSON.stringify({ css, js }).replaceAll("<", "\\u003c");
  return `<!doctype html><meta http-equiv="Content-Security-Policy" content="${PREVIEW_CSP}">
    <style>:root{color-scheme:light}html,body{margin:0;width:100%;height:100%;overflow:hidden}</style>
    <body><script>
      addEventListener("message", event => {
        if (event.source !== parent) return;
        if (event.data?.type === "nxa-signal")
          dispatchEvent(new CustomEvent("signal", { detail: event.data.value }));
        if (event.data?.type === "nxa-layout")
          dispatchEvent(new CustomEvent("layout", { detail: event.data.value }));
      });
      {
        const {css, js} = ${source};
        const style = document.createElement("style");
        style.textContent = css;
        document.head.append(style);
        const script = document.createElement("script");
        script.textContent = js;
        document.body.append(script);
      }
    </script>`;
}

export function createPreviewEffects(onActive, workspace) {
  const layers = new Map();
  const lastMount = new Map();
  const reduced = window.matchMedia("(prefers-reduced-motion: reduce)");
  let layout = null;

  function publishLayout(layer) {
    if (layout && layer.ready) {
      layer.frame.contentWindow?.postMessage({ type: "nxa-layout", value: layout }, "*");
    }
  }

  function clear(name) {
    const layer = layers.get(name);
    if (!layer) return;
    clearTimeout(layer.timer);
    layer.frame.remove();
    layers.delete(name);
    if (!layers.size) onActive(false);
  }

  function flush(layer) {
    layer.timer = null;
    if (layer.pending === undefined || !layer.ready) return;
    layer.frame.contentWindow?.postMessage({ type: "nxa-signal", value: layer.pending }, "*");
    layer.pending = undefined;
  }

  function handle({ name, action, css = "", js = "", value, blend = "screen" }) {
    if (name !== "background" && name !== "effects") return;
    if (action === "clear") return clear(name);
    if (reduced.matches) return;
    if (action === "emit") {
      const layer = layers.get(name);
      if (!layer || !Number.isFinite(value)) return;
      layer.pending = value;
      if (layer.ready && layer.timer === null) layer.timer = setTimeout(() => flush(layer), 33);
      return;
    }
    if (action !== "set" || typeof css !== "string" || typeof js !== "string"
        || !["screen", "normal"].includes(blend)
        || (!css && !js) || css.length + js.length > 65536) return;
    const now = performance.now();
    if (now - (lastMount.get(name) ?? -Infinity) < 250) return;
    lastMount.set(name, now);
    const others = [...layers.keys()].some((key) => key !== name);
    clear(name);
    const frame = document.createElement("iframe");
    frame.className = `preview-fx preview-${name}`;
    if (name === "effects" && blend === "normal") frame.className += " preview-effects-normal";
    frame.setAttribute("sandbox", "allow-scripts");
    frame.setAttribute("aria-hidden", "true");
    frame.inert = true;
    frame.tabIndex = -1;
    frame.referrerPolicy = "no-referrer";
    const layer = { frame, ready: false, timer: null };
    layers.set(name, layer);
    frame.onload = () => {
      if (layers.get(name) !== layer) return;
      if (layer.ready) return clear(name);
      layer.ready = true;
      flush(layer);
      publishLayout(layer);
    };
    frame.srcdoc = layerDocument(css, js);
    const container = name === "effects" && workspace ? workspace : document.body;
    container.append(frame);
    if (!others) onActive(true);
  }

  function reset() {
    for (const name of layers.keys()) clear(name);
  }

  reduced.addEventListener("change", reset);
  return {
    handle, reset,
    updateLayout(next) {
      layout = next;
      for (const layer of layers.values()) publishLayout(layer);
    },
    dispose() {
      reduced.removeEventListener("change", reset);
      reset();
    },
  };
}
