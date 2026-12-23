export const SITE_REGIONS = [
  "nav", "hero", "hero.title", "hero.intro", "hero.media", "workspace",
  "workspace.title", "workspace.intro", "workspace.frame", "workspace.toolbar",
  "workspace.notice", "workspace.before", "workspace.after", "overview", "overview.title", "install",
];

export const SITE_SECTIONS = ["hero", "workspace", "overview", "install"];

const PALETTE = ["background", "panel", "text", "muted", "accent", "border"];
const EDITABLE_TEXT = [
  "hero.title", "hero.intro", "workspace.title", "workspace.intro",
  "workspace.notice", "workspace.before", "workspace.after", "overview.title",
];
const OPTIONAL_REGIONS = ["hero.intro", "hero.media", "workspace.intro", "workspace.notice"];
const LAYOUT_OPTIONS = {
  width: ["contained", "wide", "full"],
  hero: ["split", "stacked", "reverse"],
  align: ["start", "center"],
  spacing: ["compact", "regular", "loose"],
  notice: ["above", "below"],
};

function record(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function selection(value, options) {
  return Array.isArray(value) && value.length <= options.length
    && new Set(value).size === value.length && value.every((item) => options.includes(item));
}

// The payload is a complete replacement; reject invalid fields before applying any.
export function parseSiteAppearance(input) {
  if (!record(input) || Object.keys(input).some((key) => !["theme", "layout", "text"].includes(key))) return null;
  const { theme = {}, layout = {}, text = {} } = input;
  if (![theme, layout, text].every(record)) return null;
  for (const [key, value] of Object.entries(theme)) {
    if (key === "radius") {
      if (!Number.isInteger(value) || value < 0 || value > 32) return null;
    } else if (!PALETTE.includes(key) || typeof value !== "string" || !/^#[0-9a-f]{6}$/i.test(value)) {
      return null;
    }
  }
  for (const [key, value] of Object.entries(layout)) {
    if (key === "order" || key === "hide") {
      if (!selection(value, key === "order" ? SITE_SECTIONS : OPTIONAL_REGIONS)) return null;
    } else if (!Object.hasOwn(LAYOUT_OPTIONS, key) || !LAYOUT_OPTIONS[key].includes(value)) {
      return null;
    }
  }
  for (const [key, value] of Object.entries(text)) {
    if (!EDITABLE_TEXT.includes(key) || typeof value !== "string"
        || !value.trim() || value.length > 280 || /[\u0000-\u001f\u007f]/.test(value)) return null;
  }
  return { theme, layout, text };
}

function readLayout() {
  const regions = {};
  const fullscreen = document.fullscreenElement ?? document.querySelector(".vm-workspace.is-page-fullscreen");
  for (const name of SITE_REGIONS) {
    const element = document.querySelector(`[data-nxa-region="${name}"]`);
    const rect = element?.getBoundingClientRect();
    if (!rect?.width || !rect.height || (fullscreen && !fullscreen.contains(element))) continue;
    regions[name] = { x: rect.x, y: rect.y, width: rect.width, height: rect.height };
  }
  return {
    viewport: { width: window.innerWidth, height: window.innerHeight },
    fullscreen: Boolean(fullscreen),
    regions,
  };
}

export function observeSiteLayout(publish) {
  let pending = null;
  let previous = "";
  const schedule = () => {
    if (pending !== null) return;
    pending = window.requestAnimationFrame(() => {
      pending = null;
      const layout = readLayout();
      const serialized = JSON.stringify(layout);
      if (serialized === previous) return;
      previous = serialized;
      publish(layout);
    });
  };
  const resize = new ResizeObserver(schedule);
  resize.observe(document.body);
  for (const element of document.querySelectorAll("[data-nxa-region]")) resize.observe(element);
  window.addEventListener("scroll", schedule, { capture: true, passive: true });
  window.addEventListener("resize", schedule);
  document.addEventListener("fullscreenchange", schedule);
  window.visualViewport?.addEventListener("resize", schedule);
  window.visualViewport?.addEventListener("scroll", schedule);
  schedule();
  return {
    schedule,
    dispose() {
      if (pending !== null) window.cancelAnimationFrame(pending);
      resize.disconnect();
      window.removeEventListener("scroll", schedule, true);
      window.removeEventListener("resize", schedule);
      document.removeEventListener("fullscreenchange", schedule);
      window.visualViewport?.removeEventListener("resize", schedule);
      window.visualViewport?.removeEventListener("scroll", schedule);
    },
  };
}
