import { LanguageDescription } from "@codemirror/language";
import { languages } from "@codemirror/language-data";

const FALLBACK_LANGUAGES = {
  svelte: "HTML",
  astro: "HTML",
  jsonc: "JSON",
  json5: "JSON",
  env: "Shell",
  qjs: "JavaScript",
};

export function languageForFilename(filename) {
  const base = String(filename).split("/").pop() ?? "";
  const direct = LanguageDescription.matchFilename(languages, base);
  if (direct) return direct;
  const extension = base.includes(".") ? base.slice(base.lastIndexOf(".") + 1).toLowerCase() : "";
  const fallback = FALLBACK_LANGUAGES[extension];
  return fallback ? LanguageDescription.matchLanguageName(languages, fallback) : null;
}
