// Browser input guards for the website demo: disable page zoom and keep wheel
// scrolling contained inside the WebVM workspace.

const ZOOM_KEYS = new Set(["+", "-", "=", "_", "0"]);
const ZOOM_CODES = new Set(["Equal", "NumpadAdd", "Minus", "NumpadSubtract", "Digit0", "Numpad0"]);
const DIALOG_SCROLLERS = new WeakMap();

function targetElement(target) {
  if (!target) return null;
  return target.nodeType === 1 ? target : target.parentElement || null;
}

function scrollRange(element) {
  if (!element || element.nodeType !== 1) return 0;
  const range = element.scrollHeight - element.clientHeight;
  if (range <= 0.5) return 0;
  const view = element.ownerDocument?.defaultView;
  const overflowY = view?.getComputedStyle(element).overflowY;
  if (overflowY !== "auto" && overflowY !== "scroll" && overflowY !== "overlay") return 0;
  return range;
}

function canScrollVertically(element, deltaY) {
  const range = scrollRange(element);
  if (!range) return false;
  return deltaY > 0 ? element.scrollTop < range - 0.5 : element.scrollTop > 0.5;
}

function findInnerScroller(target, boundary, deltaY) {
  let hasScroller = false;
  for (let node = targetElement(target); node && node !== boundary; node = node.parentElement) {
    const range = scrollRange(node);
    if (!range) continue;
    hasScroller = true;
    if (deltaY > 0 ? node.scrollTop < range - 0.5 : node.scrollTop > 0.5) return node;
  }
  if (hasScroller) return null;
  // Headers, navigation columns and modal backdrops are not scrollable
  // themselves; keep an open dialog's main content scrollable from there.
  return findOpenDialogScroller(target, deltaY);
}

function findDialogScroller(dialog, deltaY) {
  const cached = DIALOG_SCROLLERS.get(dialog);
  if (cached?.isConnected) {
    if (canScrollVertically(cached, deltaY)) return cached;
    if (scrollRange(cached)) return null;
  }
  let best = null;
  let bestArea = 0;
  for (const candidate of dialog.querySelectorAll("*")) {
    if (!canScrollVertically(candidate, deltaY)) continue;
    const rect = candidate.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) continue;
    const area = rect.width * rect.height;
    if (area > bestArea) {
      best = candidate;
      bestArea = area;
    }
  }
  if (best) DIALOG_SCROLLERS.set(dialog, best);
  return best;
}

function findOpenDialogScroller(target, deltaY) {
  const element = targetElement(target);
  const doc = element?.ownerDocument;
  if (!doc) return null;
  const dialog = element?.closest?.("dialog[open]") || doc.querySelector("dialog[open]");
  if (!dialog) return null;
  return findDialogScroller(dialog, deltaY);
}

function scrollElementBy(element, deltaY, deltaMode) {
  let pixels = deltaY;
  if (deltaMode === 1) pixels *= 16;
  else if (deltaMode === 2) pixels *= element.clientHeight;
  element.scrollTop += pixels;
}

// xterm.js scrolls through its own JS scrollable and consumes wheel events
// while it can scroll. A wheel event that bubbles out of a terminal is already
// at a boundary or has no scrollback, so it must not scroll the page.
function isTerminalWheel(target) {
  return Boolean(targetElement(target)?.closest?.(".vm-terminal"));
}

export function containWheel(target) {
  if (!target?.addEventListener) return () => {};
  const boundary = target.nodeType === 1 ? target : null;
  const onWheel = (event) => {
    if (event.defaultPrevented || event.ctrlKey || !event.deltaY) return;
    if (boundary) {
      if (isTerminalWheel(event.target)) {
        event.preventDefault();
        return;
      }
      if (!findInnerScroller(event.target, boundary, event.deltaY)) event.preventDefault();
      return;
    }
    // The embedded Web client is scrolled explicitly so decorative
    // overflow:hidden children and modal chrome cannot swallow wheel input,
    // and so scroll chaining never reaches the page scrollbar.
    event.preventDefault();
    const scroller = findInnerScroller(event.target, null, event.deltaY);
    if (scroller) scrollElementBy(scroller, event.deltaY, event.deltaMode);
  };
  target.addEventListener("wheel", onWheel, { passive: false });
  return () => target.removeEventListener("wheel", onWheel);
}

export function lockZoom(view) {
  if (!view?.document) return () => {};
  const doc = view.document;
  const onWheel = (event) => {
    if (event.ctrlKey) event.preventDefault();
  };
  const onKeyDown = (event) => {
    if (event.altKey || !(event.ctrlKey || event.metaKey)) return;
    if (ZOOM_KEYS.has(event.key) || ZOOM_CODES.has(event.code)) event.preventDefault();
  };
  const onGesture = (event) => event.preventDefault();
  view.addEventListener("wheel", onWheel, { passive: false });
  view.addEventListener("keydown", onKeyDown, true);
  doc.addEventListener("gesturestart", onGesture, { passive: false });
  doc.addEventListener("gesturechange", onGesture, { passive: false });
  const root = doc.documentElement;
  const previousTouchAction = root?.style.touchAction;
  if (root) root.style.touchAction = "pan-x pan-y";
  return () => {
    view.removeEventListener("wheel", onWheel);
    view.removeEventListener("keydown", onKeyDown, true);
    doc.removeEventListener("gesturestart", onGesture);
    doc.removeEventListener("gesturechange", onGesture);
    if (root) root.style.touchAction = previousTouchAction || "";
  };
}

// The embedded nxa Web shell is same-origin with the outer site. Block
// navigations that would load an outer-site document inside the iframe and
// nest the site in itself; same-document fragment links stay usable.
function outerSiteNavigation(view, reference) {
  const current = view?.location;
  if (!current || typeof current.href !== "string") return null;
  let url;
  try {
    url = new URL(String(reference ?? ""), current.href);
  } catch {
    return null;
  }
  if (url.origin !== current.origin) return null;
  if (url.pathname === current.pathname && url.search === current.search) return null;
  return url;
}

function eventAnchor(event) {
  const path = typeof event.composedPath === "function" ? event.composedPath() : [];
  for (const node of path) {
    if (node?.nodeType === 1 && node.matches?.("a[href]")) return node;
  }
  return targetElement(event.target)?.closest?.("a[href]") ?? null;
}

export function guardOwnOriginNavigation(view) {
  const doc = view?.document;
  if (!doc?.addEventListener || !doc?.removeEventListener) return () => {};
  const onClick = (event) => {
    if (event.defaultPrevented || (event.type === "auxclick" && event.button !== 1)) return;
    const anchor = eventAnchor(event);
    if (!anchor) return;
    const href = anchor.href || anchor.getAttribute?.("href");
    if (href && outerSiteNavigation(view, href)) event.preventDefault();
  };
  const onSubmit = (event) => {
    if (event.defaultPrevented) return;
    const form = targetElement(event.target);
    if (!form || form.tagName?.toLowerCase() !== "form") return;
    const submitter = event.submitter;
    const action = submitter?.getAttribute?.("formaction") ?? form.getAttribute?.("action");
    if (action && outerSiteNavigation(view, action)) event.preventDefault();
  };
  doc.addEventListener("click", onClick, { capture: true });
  doc.addEventListener("auxclick", onClick, { capture: true });
  doc.addEventListener("submit", onSubmit, { capture: true });

  const navigation = view.navigation;
  const onNavigate = (event) => {
    if (event.cancelable === false || !event.destination?.url) return;
    if (outerSiteNavigation(view, event.destination.url)) event.preventDefault();
  };
  navigation?.addEventListener?.("navigate", onNavigate);
  return () => {
    doc.removeEventListener("click", onClick, { capture: true });
    doc.removeEventListener("auxclick", onClick, { capture: true });
    doc.removeEventListener("submit", onSubmit, { capture: true });
    navigation?.removeEventListener?.("navigate", onNavigate);
  };
}

export function guardEmbeddedView(frame) {
  let view;
  try {
    view = frame?.contentWindow;
  } catch {
    return () => {};
  }
  if (!view?.document) return () => {};
  try {
    const doc = view.document;
    const style = doc.createElement("style");
    style.dataset.nxaWheelGuard = "";
    style.textContent = [
      "html, body { overscroll-behavior: none; }",
      "main, .sidebar-scroll, .settings-content, .settings-nav, .popover-panel,",
      ".skills-body, .helper-response-modal-body, .side-question-body { overscroll-behavior: contain; }",
    ].join("\n");
    (doc.head || doc.documentElement)?.appendChild(style);
    const releaseWheel = containWheel(view);
    const unlockZoom = lockZoom(view);
    const releaseNavigation = guardOwnOriginNavigation(view);
    return () => {
      releaseNavigation();
      releaseWheel();
      unlockZoom();
      style.remove();
    };
  } catch {
    return () => {};
  }
}
