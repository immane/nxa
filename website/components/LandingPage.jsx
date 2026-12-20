"use client";

import { useEffect, useState } from "react";
import { useI18n, LOCALES } from "./I18n";
import WebVmWorkspace from "./WebVmWorkspace";
import { lockZoom } from "./inputGuards";

function CopyButton({ target, labelKey = "ui.copy", copiedKey = "ui.copied", selectKey = "ui.select", className = "copy" }) {
  const { t } = useI18n();
  const [state, setState] = useState("idle");
  const copy = async () => {
    const source = document.getElementById(target);
    try {
      await navigator.clipboard.writeText(source?.textContent ?? "");
      setState("done");
    } catch {
      setState("select");
    }
    setTimeout(() => setState("idle"), 1600);
  };
  const text = state === "done" ? t(copiedKey, "copied") : state === "select" ? t(selectKey, "select") : t(labelKey, "copy");
  return (
    <button className={className} type="button" onClick={copy} data-state={state === "done" ? "done" : undefined}>
      {text}
    </button>
  );
}

export default function LandingPage() {
  const { locale, setLocale, t } = useI18n();

  useEffect(() => lockZoom(window), []);

  useEffect(() => {
    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) return undefined;
    const targets = document.querySelectorAll(".section > .section-head, .step");
    const reveal = new IntersectionObserver((entries) => {
      for (const entry of entries) {
        if (!entry.isIntersecting) continue;
        entry.target.classList.add("in");
        reveal.unobserve(entry.target);
      }
    }, { rootMargin: "0px 0px -8% 0px" });
    targets.forEach((element) => {
      element.classList.add("reveal");
      reveal.observe(element);
    });
    return () => reveal.disconnect();
  }, []);

  useEffect(() => {
    const links = new Map(
      Array.from(document.querySelectorAll('.nav nav a[href^="#"]')).map((a) => [a.getAttribute("href")?.slice(1), a]),
    );
    const sections = Array.from(links.keys()).map((id) => document.getElementById(id)).filter(Boolean);
    const spy = new IntersectionObserver((entries) => {
      for (const entry of entries) {
        if (!entry.isIntersecting) continue;
        links.forEach((a) => a.removeAttribute("aria-current"));
        links.get(entry.target.id)?.setAttribute("aria-current", "true");
      }
    }, { rootMargin: "-45% 0px -50% 0px" });
    sections.forEach((section) => spy.observe(section));
    return () => spy.disconnect();
  }, []);

  return (
    <>
      <a className="skip" href="#main">{t("nav.skip", "Skip to content")}</a>
      <header className="nav" id="top">
        <a className="brand" href="#top" aria-label={t("nav.home", "nxa home")}>
          <img src="/assets/nxa-icon.svg" alt="" width={22} height={22} />
          <span>nxa</span>
        </a>
        <nav aria-label={t("nav.primary", "Primary")}>
          <ul>
            <li><a href="#features">{t("nav.features", "what to build")}</a></li>
            <li><a href="#demo">{t("nav.demo", "try it")}</a></li>
            <li><a href="#install">{t("nav.install", "install")}</a></li>
          </ul>
        </nav>
        <div className="nav-tools">
          <div className="language-control">
            <svg className="language-globe" viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
              <circle cx="12" cy="12" r="9" />
              <ellipse cx="12" cy="12" rx="4" ry="9" />
              <path d="M3 12h18" />
            </svg>
            <span className="language-name" aria-hidden="true" lang={locale}>{LOCALES.find((item) => item.id === locale)?.label || "English"}</span>
            <svg className="language-arrow" viewBox="0 0 12 12" width="12" height="12" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
              <path d="m3 4.5 3 3 3-3" />
            </svg>
            <select
              id="lang-select"
              className="lang-select"
              aria-label={t("nav.language", "Language")}
              value={locale}
              onChange={(event) => setLocale(event.target.value, { syncUrl: true })}
            >
              {LOCALES.map((item) => (
                <option key={item.id} value={item.id} lang={item.id}>{item.label}</option>
              ))}
            </select>
          </div>
          <a
            className="nav-cta nav-github"
            href="https://github.com/immane/nxa"
            title="GitHub"
          >
            <svg viewBox="0 0 16 16" width="16" height="16" fill="currentColor" aria-hidden="true">
              <path d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.013 8.013 0 0016 8c0-4.42-3.58-8-8-8z" />
            </svg>
            <span>github</span>
          </a>
        </div>
      </header>

      <main id="main">
        <section className="hero" aria-labelledby="hero-title">
          <div className="hero-copy">
            <p className="eyebrow"><span className="dot" aria-hidden="true" />nxa / {t("hero.preview", "preview")}</p>
            <h1 id="hero-title">
              <span className="logo" aria-hidden="true"><span className="chev">&gt;</span>nxa</span>
              <span className="visually-hidden">nxa</span>
              <span className="title-line">Nano eXecution Agent.</span>
              <span className="title-line dim">{t("hero.tagline", "Small by design.")}</span>
            </h1>
            <p className="lede" dangerouslySetInnerHTML={{ __html: t("hero.lede", "") }} />
            <div className="actions">
              <a className="btn primary" href="#demo">
                <svg aria-hidden="true" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2"><path d="m4 5 7 7-7 7m9-1h8" /></svg>
                {t("nav.demo", "try it")}
              </a>
              <a className="btn" href="https://github.com/immane/nxa/releases">
                <svg aria-hidden="true" width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2"><path d="M12 3v12m-5-5 5 5 5-5M4 15v5h16v-5" /></svg>
                {t("hero.download", "download latest")}
              </a>
              <a className="btn ghost" href="https://github.com/immane/nxa/blob/main/QUICKSTART.md">{t("hero.quickstart", "quickstart →")}</a>
            </div>
            <p className="note">{t("hero.note", "macOS arm64 · Linux x86_64 · Windows x64 · MIT licensed")}</p>
          </div>

          <section id="features" className="features-panel" aria-labelledby="features-title">
            <header className="section-head">
              <svg className="pixel-terminal" viewBox="0 0 62 54" aria-hidden="true" shapeRendering="crispEdges">
                <path fill="#194e37" d="M14 6h36v3h4v30h-4v4H14zM9 46h43v5H9z" />
                <path fill="#88e8af" d="M10 6h34v3h3v31H7V9h3zM5 44h39v4H5z" />
                <path fill="#cef9d9" d="M10 6h34v2H10zM7 9h2v30H7zM5 44h39v1H5z" />
                <path fill="#0b271e" d="M11 10h32v22H11zM31 35h12v2H31zM11 35h3v2h-3zM9 46h4v1H9zm6 0h4v1h-4zm6 0h15v1H21z" />
                <path fill="currentColor" d="M17 15h3v3h3v3h3v2h-3v3h-3v3h-3v-4h3v-2h2v-2h-2v-2h-3zM27 26h10v3H27zM56 1h2v3h3v2h-3v3h-2V6h-3V4h3zM1 29h2v2H1z" />
              </svg>
              <p className="kicker">00 / <span>{t("nav.features", "what to build")}</span></p>
              <h2 id="features-title">{t("features.title", "What could you build with nxa?")}</h2>
              <p className="section-intro text-balance">{t("features.intro", "")}</p>
            </header>
            <div className="features">
              {[
                ["features.edge", "features.edge.body"],
                ["features.messaging", "features.messaging.body"],
                ["features.remote", "features.remote.body"],
                ["features.assemble", "features.assemble.body"],
              ].map(([titleKey, bodyKey], index) => (
                <details name="ideas" key={titleKey} open={index === 0}>
                  <summary>
                    <span aria-hidden="true">0{index + 1}</span>
                    {t(titleKey, "")}
                  </summary>
                  <p>{t(bodyKey, "")}</p>
                </details>
              ))}
            </div>
          </section>
        </section>

        <WebVmWorkspace />

        <section id="install" className="section" aria-labelledby="install-title">
          <header className="section-head">
            <p className="kicker">{t("install.kicker", "02 / install")}</p>
            <h2 id="install-title">{t("install.title", "Get started")}</h2>
          </header>
          <p>macOS arm64 · Linux x86_64</p>
          <div className="code">
            <pre><code id="cmd-unix">curl -fsSL https://raw.githubusercontent.com/immane/nxa/main/scripts/get.sh | sh</code></pre>
            <CopyButton target="cmd-unix" />
          </div>
          <p>Windows x64 · PowerShell</p>
          <div className="code">
            <pre><code id="cmd-win">irm https://raw.githubusercontent.com/immane/nxa/main/scripts/get.ps1 | iex</code></pre>
            <CopyButton target="cmd-win" />
          </div>
          <p><code>nxa</code> → Provider → API Key → Enter</p>
          <div className="install">
            <div className="step">
              <h3>{t("install.macos.title", "macOS · Apple Silicon")}</h3>
              <p>{t("install.macos.body", "")}</p>
              <a className="btn primary" href="https://github.com/immane/nxa/releases">{t("install.macos.button", "download .dmg")}</a>
            </div>
            <div className="step">
              <h3>{t("install.linux.title", "Linux · x86_64")}</h3>
              <p dangerouslySetInnerHTML={{ __html: t("install.linux.body", "") }} />
              <a className="btn" href="https://github.com/immane/nxa/releases">{t("install.linux.button", "download .tar.gz")}</a>
            </div>
            <div className="step">
              <h3>{t("install.windows.title", "Windows · x64")}</h3>
              <p dangerouslySetInnerHTML={{ __html: t("install.windows.body", "") }} />
              <a className="btn" href="https://github.com/immane/nxa/releases">{t("install.windows.button", "download .zip")}</a>
            </div>
            <div className="step">
              <h3>{t("install.source.title", "From source")}</h3>
              <p>{t("install.source.body", "")}</p>
              <div className="code">
                <pre><code id="cmd-src">git clone https://github.com/immane/nxa
cd nxa
cargo run -p nxa-tui --locked</code></pre>
                <CopyButton target="cmd-src" />
              </div>
            </div>
          </div>
          <p className="fine" dangerouslySetInnerHTML={{ __html: t("install.note", "") }} />
        </section>
      </main>

      <footer className="foot">
        <p><span className="g">&gt;</span> nxa · MIT · © 2026 Lam K.</p>
        <p>
          <a href="https://github.com/immane/nxa">{t("footer.source", "source")}</a> ·{" "}
          <a href="https://github.com/immane/nxa/releases">{t("footer.releases", "releases")}</a> ·{" "}
          <a href="https://github.com/immane/nxa/blob/main/docs/index.md">{t("footer.docs", "docs")}</a>
        </p>
      </footer>
    </>
  );
}
