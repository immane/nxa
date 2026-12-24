"use client";

import { useEffect, useRef, useState } from "react";
import { useI18n } from "./I18n";
import { seasonalTheme } from "../lib/seasonal-theme.js";

const storageKey = "nxa.website.theme";
const themes = [
  ["auto", "theme.auto"],
  ["default", "theme.default"],
  ["christmas", "theme.christmas"],
];

function Snowfall() {
  return (
    <span className="snowfall" aria-hidden="true">
      {Array.from({ length: 80 }, (_, i) => (
        <i key={i} style={{
          left: `${(i * 37) % 101}%`,
          "--size": `${2 + i % 4}px`,
          "--fall": `${10 + (i * 7) % 13}s`,
          "--delay": `${-((i * 53) % 97) / 5}s`,
        }} />
      ))}
    </span>
  );
}

export default function ThemePicker({ suspended }) {
  const { t } = useI18n();
  const [preference, setPreference] = useState("auto");
  const [season, setSeason] = useState("default");
  const selectedTheme = preference === "auto" ? season : preference;
  const theme = suspended ? "default" : selectedTheme;
  const [openedBy, setOpenedBy] = useState(null);
  const open = openedBy !== null;
  const picker = useRef(null);
  const trigger = useRef(null);

  useEffect(() => {
    try {
      const saved = localStorage.getItem(storageKey);
      if (themes.some(([id]) => id === saved)) setPreference(saved);
    } catch { /* Storage is optional. */ }
  }, []);

  useEffect(() => {
    if (preference !== "auto") return;
    let timer;
    function refresh() {
      const now = new Date();
      setSeason(seasonalTheme(now));
      const midnight = new Date(now);
      midnight.setHours(24, 0, 0, 0);
      clearTimeout(timer);
      timer = setTimeout(refresh, midnight - now);
    }
    refresh();
    window.addEventListener("pageshow", refresh);
    return () => {
      clearTimeout(timer);
      window.removeEventListener("pageshow", refresh);
    };
  }, [preference]);

  useEffect(() => {
    document.body.dataset.theme = theme;
    return () => { delete document.body.dataset.theme; };
  }, [theme]);

  useEffect(() => {
    if (!open) return;
    const dismiss = (event) => {
      if (!picker.current?.contains(event.target)) setOpenedBy(null);
    };
    document.addEventListener("pointerdown", dismiss);
    return () => document.removeEventListener("pointerdown", dismiss);
  }, [open]);

  function close() {
    setOpenedBy(null);
    trigger.current.focus({ preventScroll: true });
  }

  function choose(id) {
    setPreference(id);
    try { localStorage.setItem(storageKey, id); } catch { /* Keep the in-page selection. */ }
    close();
  }

  return (
    <>
      <span className="theme-picker" ref={picker}
        onPointerEnter={(event) => { if (!open && event.pointerType === "mouse") setOpenedBy("hover"); }}
        onPointerLeave={() => { if (openedBy === "hover") setOpenedBy(null); }}
        onBlur={(event) => { if (!event.currentTarget.contains(event.relatedTarget)) setOpenedBy(null); }}
        onKeyDown={(event) => { if (open && event.key === "Escape") close(); }}
      >
        <button ref={trigger} type="button" aria-expanded={open} aria-controls="theme-options"
          onClick={() => setOpenedBy(openedBy === "click" ? null : "click")}>
          {t("footer.theme")}
        </button>
        <span id="theme-options" hidden={!open}>
          {themes.map(([id, label]) => (
            <button key={id} type="button" aria-pressed={preference === id} onClick={() => choose(id)}>
              {t(label)}
            </button>
          ))}
        </span>
      </span>
      {theme === "christmas" && <Snowfall />}
    </>
  );
}
