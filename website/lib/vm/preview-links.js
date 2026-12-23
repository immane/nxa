import { resolvePreviewPath } from "./preview.js";

export const WORKSPACE_PREVIEW_PORT = 8000;

export function parsePreviewAddress(value, allowedPorts) {
  const trimmed = String(value || "").trim();
  if (!trimmed) return null;
  const input = /^[a-z][a-z\d+.-]*:\/\//i.test(trimmed) ? trimmed : `http://${trimmed}`;
  let url;
  try {
    url = new URL(input);
  } catch {
    return null;
  }
  if (
    url.protocol !== "http:"
    || (url.hostname !== "localhost" && url.hostname !== "127.0.0.1")
    || url.username
    || url.password
  ) return null;
  const port = url.port ? Number(url.port) : 80;
  if (!Array.isArray(allowedPorts) || !allowedPorts.includes(port)) return null;
  const path = resolvePreviewPath(port, `${url.pathname}${url.search}`);
  return path ? { port, path } : null;
}

// Bind only to the trusted nxa Web document, never to the guest preview iframe.
export function bindWorkspacePreviewLinks(doc, allowedPorts, openPreview) {
  const onClick = (event) => {
    if (!event.isTrusted || event.defaultPrevented) return;
    if (event.type === "auxclick" && event.button !== 1) return;
    const link = event.target?.closest?.(".message.assistant .prose a[href]");
    if (!link || link.origin === doc.location.origin) return;
    const preview = parsePreviewAddress(link.href, allowedPorts);
    if (!preview) return;
    event.preventDefault();
    openPreview(preview);
  };
  doc.addEventListener("click", onClick);
  doc.addEventListener("auxclick", onClick);
  return () => {
    doc.removeEventListener("click", onClick);
    doc.removeEventListener("auxclick", onClick);
  };
}
