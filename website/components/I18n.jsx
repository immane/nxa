"use client";

import { createContext, useCallback, useContext, useEffect, useMemo, useState } from "react";
import en from "../i18n/en.json";
import zhCN from "../i18n/zh-CN.json";
import zhTW from "../i18n/zh-TW.json";
import ja from "../i18n/ja.json";
import ko from "../i18n/ko.json";
import de from "../i18n/de.json";
import fr from "../i18n/fr.json";
import es from "../i18n/es.json";
import ru from "../i18n/ru.json";
import ptBR from "../i18n/pt-BR.json";

export const LOCALES = [
  { id: "en", label: "English" },
  { id: "zh-CN", label: "简体中文" },
  { id: "zh-TW", label: "繁體中文" },
  { id: "ja", label: "日本語" },
  { id: "ko", label: "한국어" },
  { id: "de", label: "Deutsch" },
  { id: "fr", label: "Français" },
  { id: "es", label: "Español" },
  { id: "ru", label: "Русский" },
  { id: "pt-BR", label: "Português (Brasil)" },
];

const MESSAGES = {
  en,
  "zh-CN": zhCN,
  "zh-TW": zhTW,
  ja,
  ko,
  de,
  fr,
  es,
  ru,
  "pt-BR": ptBR,
};

export const SUPPORTED_LOCALES = LOCALES.map((item) => item.id);
const STORAGE_KEY = "nxa.locale";

export function normalizeLocale(value) {
  if (!value) return null;
  const tag = String(value).trim().toLowerCase().replace(/_/g, "-");
  if (tag.startsWith("zh")) {
    return /(^|-)hant($|-)|(^|-)(tw|hk|mo)($|-)/.test(tag) ? "zh-TW" : "zh-CN";
  }
  if (tag === "pt" || tag.startsWith("pt-")) return "pt-BR";
  const base = tag.split("-")[0];
  return SUPPORTED_LOCALES.includes(base) ? base : null;
}

function localeFromBrowser() {
  if (typeof navigator === "undefined") return null;
  for (const tag of navigator.languages || [navigator.language || "en"]) {
    const match = normalizeLocale(tag);
    if (match) return match;
  }
  return null;
}

const I18nContext = createContext(null);

export function I18nProvider({ children }) {
  const [locale, setLocaleState] = useState("en");

  const applyLocale = useCallback((next, { persist = true, syncUrl = false } = {}) => {
    const normalized = normalizeLocale(next) || "en";
    setLocaleState(normalized);
    if (persist) {
      try {
        window.localStorage.setItem(STORAGE_KEY, normalized);
      } catch {
        // Private mode or blocked storage: the page still translates.
      }
    }
    if (syncUrl) {
      try {
        const url = new URL(window.location.href);
        if (normalized === "en") url.searchParams.delete("lang");
        else url.searchParams.set("lang", normalized);
        window.history.replaceState(null, "", url);
      } catch {}
    }
    return normalized;
  }, []);

  useEffect(() => {
    const params = new URLSearchParams(window.location.search);
    const urlLocale = normalizeLocale(params.get("lang"));
    let stored = null;
    try {
      stored = normalizeLocale(window.localStorage.getItem(STORAGE_KEY));
    } catch {}
    const initial = urlLocale || stored || localeFromBrowser() || "en";
    if (initial !== "en" || urlLocale) {
      setLocaleState(initial);
      try {
        window.localStorage.setItem(STORAGE_KEY, initial);
      } catch {}
    }
    const onPop = () => {
      const next = normalizeLocale(new URLSearchParams(window.location.search).get("lang")) || "en";
      applyLocale(next, { persist: false, syncUrl: false });
    };
    window.addEventListener("popstate", onPop);
    return () => window.removeEventListener("popstate", onPop);
  }, [applyLocale]);

  useEffect(() => {
    const messages = MESSAGES[locale] || en;
    const applyMeta = () => {
      document.documentElement.lang = locale;
      if (messages["meta.title"]) {
        document.title = messages["meta.title"];
        document.querySelector('meta[property="og:title"]')?.setAttribute("content", messages["meta.title"]);
      }
      if (messages["meta.description"]) {
        document.querySelector('meta[name="description"]')?.setAttribute("content", messages["meta.description"]);
        document.querySelector('meta[property="og:description"]')?.setAttribute("content", messages["meta.description"]);
      }
    };
    applyMeta();
    // Next's metadata hydration can commit the static title just after the
    // first client effect; re-apply once hydration is settled.
    const timer = window.setTimeout(applyMeta, 50);
    return () => window.clearTimeout(timer);
  }, [locale]);

  const value = useMemo(() => {
    const messages = MESSAGES[locale] || en;
    const t = (key, fallback) => messages[key] ?? en[key] ?? fallback ?? key;
    return {
      locale,
      messages,
      setLocale: applyLocale,
      t,
    };
  }, [locale, applyLocale]);

  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>;
}

export function useI18n() {
  const context = useContext(I18nContext);
  if (!context) return { locale: "en", messages: en, setLocale: () => "en", t: (key, fallback) => en[key] ?? fallback ?? key };
  return context;
}
