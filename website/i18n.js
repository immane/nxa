// nxa website: small client-side localization. English stays in the HTML as
// the no-JS baseline; other locales are fetched from i18n/<tag>.json.
(() => {
  "use strict";

  const SUPPORTED = ["en", "zh-CN", "zh-TW", "ja", "ko", "de", "fr", "es", "ru", "pt-BR"];
  const DEFAULT = "en";
  const STORAGE_KEY = "nxa.locale";
  const select = document.getElementById("lang-select");
  const control = document.querySelector(".language-control");
  const languageName = control?.querySelector(".language-name");
  const cache = new Map();

  const showLanguage = (locale) => {
    if (!select) return;
    select.value = locale;
    const option = select.selectedOptions[0];
    if (option && languageName) {
      languageName.textContent = option.label;
      languageName.lang = option.lang;
    }
  };

  const normalize = (value) => {
    if (!value) return null;
    const tag = String(value).trim().toLowerCase().replace(/_/g, "-");
    if (tag.startsWith("zh")) {
      return /(^|-)hant($|-)|(^|-)(tw|hk|mo)($|-)/.test(tag) ? "zh-TW" : "zh-CN";
    }
    if (tag === "pt" || tag.startsWith("pt-")) return "pt-BR";
    const base = tag.split("-")[0];
    return SUPPORTED.includes(base) ? base : null;
  };

  const fromUrl = () => normalize(new URLSearchParams(window.location.search).get("lang"));

  const stored = () => {
    try {
      return normalize(window.localStorage.getItem(STORAGE_KEY));
    } catch {
      return null;
    }
  };

  const fromBrowser = () => {
    for (const tag of navigator.languages || [navigator.language]) {
      const match = normalize(tag);
      if (match) return match;
    }
    return null;
  };

  const copyLabel = (messages) => messages["ui.copy"];

  const apply = (messages, locale) => {
    for (const element of document.querySelectorAll("[data-i18n]")) {
      const value = messages[element.dataset.i18n];
      // Dictionary files are same-origin release assets and may carry the
      // same inline markup (<b>, <code>, links) as the English source.
      if (typeof value === "string") element.innerHTML = value;
    }
    for (const element of document.querySelectorAll("[data-i18n-attr]")) {
      for (const pair of element.dataset.i18nAttr.split(",")) {
        const [attribute, key] = pair.split(":").map((part) => part.trim());
        const value = messages[key];
        if (attribute && typeof value === "string") element.setAttribute(attribute, value);
      }
    }
    const title = messages["meta.title"];
    if (title) {
      document.title = title;
      document.querySelector('meta[property="og:title"]')?.setAttribute("content", title);
    }
    const description = messages["meta.description"];
    if (description) {
      document.querySelector('meta[name="description"]')?.setAttribute("content", description);
      document
        .querySelector('meta[property="og:description"]')
        ?.setAttribute("content", description);
    }
    if (select && messages["nav.language"]) {
      select.setAttribute("aria-label", messages["nav.language"]);
    }
    const copy = copyLabel(messages);
    if (copy) {
      document.querySelectorAll("[data-copy]").forEach((button) => {
        if (button.dataset.state !== "done") button.textContent = copy;
      });
    }
    document.documentElement.lang = locale;
  };

  const updateUrl = (locale) => {
    const url = new URL(window.location.href);
    if (locale === DEFAULT) url.searchParams.delete("lang");
    else url.searchParams.set("lang", locale);
    window.history.replaceState(null, "", url);
  };

  const setLocale = async (locale, { persist = true, syncUrl = false } = {}) => {
    let messages = cache.get(locale);
    if (!messages) {
      try {
        const response = await fetch(`i18n/${locale}.json`, { cache: "no-cache" });
        if (!response.ok) throw new Error(`HTTP ${response.status}`);
        messages = await response.json();
        cache.set(locale, messages);
      } catch {
        if (locale !== DEFAULT) {
          return setLocale(DEFAULT, { persist: false, syncUrl: false });
        }
        return false;
      }
    }
    apply(messages, locale);
    window.NXA_I18N = {
      locale,
      messages,
      t: (key, fallback) => messages[key] ?? fallback,
    };
    showLanguage(locale);
    if (persist) {
      try {
        window.localStorage.setItem(STORAGE_KEY, locale);
      } catch {
        // Private mode or blocked storage: the page still translates.
      }
    }
    if (syncUrl) updateUrl(locale);
    document.dispatchEvent(new CustomEvent("nxa:locale", { detail: { locale } }));
    return true;
  };

  select?.addEventListener("change", async () => {
    showLanguage(select.value);
    if (!(await setLocale(select.value, { syncUrl: true }))) {
      showLanguage(document.documentElement.lang);
    }
  });
  if (select && control) control.hidden = false;

  window.addEventListener("popstate", () => {
    setLocale(fromUrl() || DEFAULT, { persist: false });
  });

  document.documentElement.dataset.i18nReady = "loading";
  const explicit = fromUrl() || stored();
  const initial = explicit || fromBrowser() || DEFAULT;
  if (!explicit && initial === DEFAULT) {
    // The markup is already English; skip a redundant request.
    document.documentElement.dataset.i18nReady = "ready";
  } else {
    setLocale(initial).then((ok) => {
      if (ok) document.documentElement.dataset.i18nReady = "ready";
    });
  }
})();
