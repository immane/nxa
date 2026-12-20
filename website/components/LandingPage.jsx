"use client";

import { useEffect, useRef, useState } from "react";
import { useI18n, LOCALES } from "./I18n";
import WebVmWorkspace from "./WebVmWorkspace";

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

function SurfacesTabs({ t }) {
  const tabs = [
    { id: "web", label: "Web", image: "/assets/web.jpg", width: 1800, height: 1315, altKey: "surfaces.web.alt", bodyKey: "surfaces.web.body" },
    { id: "app", label: "App", image: "/assets/appearance.jpg", width: 1800, height: 1307, altKey: "surfaces.desktop.alt", bodyKey: "surfaces.desktop.body" },
    { id: "tui", label: "TUI", image: "/assets/tui.png", width: 1100, height: 698, altKey: "surfaces.tui.alt", bodyKey: "surfaces.tui.body" },
    { id: "cli", label: "CLI" },
  ];
  const [active, setActive] = useState("web");
  const refs = useRef({});
  const onKeyDown = (event, index) => {
    const keys = { ArrowRight: 1, ArrowLeft: -1, Home: -index, End: tabs.length - 1 - index };
    if (!(event.key in keys)) return;
    event.preventDefault();
    const next = tabs[(index + keys[event.key] + tabs.length) % tabs.length];
    setActive(next.id);
    refs.current[next.id]?.focus();
  };
  return (
    <div className="tabs" data-tabs>
      <div className="tablist" role="tablist" aria-label={t("surfaces.aria", "Surfaces")}>
        {tabs.map((tab, index) => (
          <button
            key={tab.id}
            ref={(element) => { refs.current[tab.id] = element; }}
            type="button"
            role="tab"
            id={`tab-${tab.id}`}
            aria-controls={`panel-${tab.id}`}
            aria-selected={active === tab.id}
            tabIndex={active === tab.id ? 0 : -1}
            onClick={() => setActive(tab.id)}
            onKeyDown={(event) => onKeyDown(event, index)}
          >
            {tab.label}
          </button>
        ))}
      </div>
      {tabs.slice(0, 3).map((tab) => (
        <div key={tab.id} className="panel" role="tabpanel" id={`panel-${tab.id}`} aria-labelledby={`tab-${tab.id}`} hidden={active !== tab.id}>
          <img src={tab.image} width={tab.width} height={tab.height} loading="lazy" alt={t(tab.altKey, "")} />
          <p dangerouslySetInnerHTML={{ __html: t(tab.bodyKey, "") }} />
        </div>
      ))}
      <div className="panel" role="tabpanel" id="panel-cli" aria-labelledby="tab-cli" hidden={active !== "cli"}>
        <div className="panel-text">
          <div className="term term-compact">
            <div className="term-bar">
              <span className="lights" aria-hidden="true"><i /><i /><i /></span>
              <span className="term-title">nxa run · CLI</span>
            </div>
            <pre className="term-body" lang="en"><code><span className="p">$</span> nxa run &apos;Hello, world!&apos;
<span className="w">Hello! 👋 Welcome — good to see you.

That&apos;s the classic programmer&apos;s greeting, so I&apos;ll assume you&apos;re here to build something. What can I help you with today — code, debugging, explanations, or something else entirely?</span></code></pre>
          </div>
          <p dangerouslySetInnerHTML={{ __html: t("surfaces.cli.body", "") }} />
          <p>
            <span dangerouslySetInnerHTML={{ __html: t("surfaces.cli.run", "") }} />{" "}
            <a href="/assets/hello-world-cli.txt" dangerouslySetInnerHTML={{ __html: t("surfaces.cli.trace", "Read the raw CLI excerpt →") }} />
          </p>
        </div>
      </div>
    </div>
  );
}

export default function LandingPage() {
  const { locale, setLocale, t } = useI18n();

  useEffect(() => {
    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) return undefined;
    const targets = document.querySelectorAll(".section-head, .card, .tabs, .numbers, .arch, .item, .step");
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
      <div className="crt" aria-hidden="true" />
      <header className="nav" id="top">
        <a className="brand" href="#top" aria-label={t("nav.home", "nxa home")}>
          <img src="/assets/nxa-icon.svg" alt="" width={22} height={22} />
          <span>nxa</span>
        </a>
        <nav aria-label={t("nav.primary", "Primary")}>
          <ul>
            <li><a href="#demo">{t("nav.demo", "try it")}</a></li>
            <li><a href="#features">{t("nav.features", "what to build")}</a></li>
            <li><a href="#surfaces">{t("nav.surfaces", "surfaces")}</a></li>
            <li><a href="#numbers">{t("nav.numbers", "numbers")}</a></li>
            <li><a href="#architecture">{t("nav.architecture", "architecture")}</a></li>
            <li><a href="#trust">{t("nav.trust", "trust")}</a></li>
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
          <a className="nav-cta" href="https://github.com/immane/nxa">github ↗</a>
        </div>
      </header>

      <main id="main">
        <section className="hero" aria-labelledby="hero-title">
          <div className="hero-copy">
            <p className="eyebrow"><span className="dot" aria-hidden="true" />latest release · <span>{t("hero.preview", "preview")}</span></p>
            <h1 id="hero-title">
              <span className="logo" aria-hidden="true"><span className="chev">&gt;</span>nxa</span>
              <span className="visually-hidden">nxa</span>
              <span className="title-line">Nano eXecution Agent.</span>
              <span className="title-line dim">{t("hero.tagline", "Small by design.")}</span>
            </h1>
            <p className="lede" dangerouslySetInnerHTML={{ __html: t("hero.lede", "") }} />
            <div className="actions">
              <a className="btn primary" href="https://github.com/immane/nxa/releases">{t("hero.download", "download latest")}</a>
              <a className="btn" href="#install">{t("hero.platforms", "all platforms ↓")}</a>
              <a className="btn ghost" href="https://github.com/immane/nxa/blob/main/QUICKSTART.md">{t("hero.quickstart", "quickstart →")}</a>
            </div>
            <p className="note">{t("hero.note", "macOS arm64 · Linux x86_64 · Windows x64 · MIT licensed")}</p>
          </div>
          <WebVmWorkspace />
        </section>

        <section className="strip" aria-label={t("strip.aria", "Highlights")}>
          <ul>
            <li><b>32.3 ms</b><span>{t("strip.mac", "warm launch → input, macOS arm64")}</span></li>
            <li><b>12.4 ms</b><span>{t("strip.linux", "warm launch → input, Linux x86_64")}</span></li>
            <li><b>1.39 MiB</b><span>{t("strip.dmg", "integrated macOS DMG")}</span></li>
            <li><b>4</b><span>{t("strip.runtime", "interfaces, one runtime")}</span></li>
          </ul>
        </section>

        <section id="features" className="section" aria-labelledby="features-title">
          <header className="section-head">
            <p className="kicker">01 / <span>{t("nav.features", "what to build")}</span></p>
            <h2 id="features-title">{t("features.title", "What could you build with nxa?")}</h2>
            <p className="section-intro text-balance">{t("features.intro", "")}</p>
          </header>
          <div className="grid features">
            {[
              ["features.edge", "features.edge.body"],
              ["features.messaging", "features.messaging.body"],
              ["features.remote", "features.remote.body"],
              ["features.personal", "features.personal.body"],
              ["features.review", "features.review.body"],
              ["features.assemble", "features.assemble.body"],
            ].map(([titleKey, bodyKey]) => (
              <article className="card" key={titleKey}>
                <h3>{t(titleKey, "")}</h3>
                <p>{t(bodyKey, "")}</p>
              </article>
            ))}
          </div>
        </section>

        <section id="surfaces" className="section" aria-labelledby="surfaces-title">
          <header className="section-head">
            <p className="kicker">{t("surfaces.kicker", "02 / surfaces")}</p>
            <h2 id="surfaces-title">{t("surfaces.title", "One runtime, four ways in")}</h2>
          </header>
          <SurfacesTabs t={t} />
        </section>

        <section id="numbers" className="section" aria-labelledby="numbers-title">
          <header className="section-head">
            <p className="kicker">{t("numbers.kicker", "03 / numbers")}</p>
            <h2 id="numbers-title">{t("numbers.title", "Fast and small, measured")}</h2>
          </header>
          <div className="numbers">
            <table>
              <caption className="visually-hidden">{t("numbers.caption", "Measured startup and package size")}</caption>
              <thead><tr><th scope="col">{t("numbers.measured", "measured")}</th><th scope="col">{t("numbers.result", "result")}</th></tr></thead>
              <tbody>
                <tr><td>{t("numbers.launch", "Warm TUI launch to composer input, median")}</td><td><b>32.3 ms</b> macOS arm64 · <b>12.4 ms</b> Linux x86_64</td></tr>
                <tr><td>{t("numbers.dmgLabel", "Integrated macOS arm64 preview, 0.4.1-beta.4")}</td><td dangerouslySetInnerHTML={{ __html: t("numbers.dmgValue", "") }} /></tr>
              </tbody>
            </table>
            <p className="fine" dangerouslySetInnerHTML={{ __html: t("numbers.note", "") }} />
          </div>
        </section>

        <section id="architecture" className="section" aria-labelledby="arch-title">
          <header className="section-head">
            <p className="kicker">{t("architecture.kicker", "04 / architecture")}</p>
            <h2 id="arch-title">{t("architecture.title", "A small core with narrow ports")}</h2>
          </header>
          <div className="arch">
            <pre className="diagram" aria-label={t("architecture.diagramAria", "")}><code>  terminal ───┐
  web ────────┼── commands ──▶ <span className="g">runtime</span> ──▶ provider port ──▶ model APIs
  macOS ──────┤
  windows ────┘◀── events ────  policy     ──▶ tool port ─────▶ sandboxed tools
                                lifecycle  ──▶ store port ────▶ session history
                                cancel</code></pre>
            <ul className="points">
              <li>{t("architecture.point1", "")}</li>
              <li>{t("architecture.point2", "")}</li>
              <li>{t("architecture.point3", "")}</li>
            </ul>
          </div>
        </section>

        <section id="trust" className="section" aria-labelledby="trust-title">
          <header className="section-head">
            <p className="kicker">{t("trust.kicker", "05 / trust")}</p>
            <h2 id="trust-title">{t("trust.title", "Safety, stated plainly")}</h2>
          </header>
          <div className="grid trust">
            {["trust.item1", "trust.item2", "trust.item3", "trust.item4", "trust.item5", "trust.item6", "trust.item7"].map((key, index) => (
              <div className={`item${index >= 4 ? " warn" : ""}`} key={key}>
                <span className="mark">{index >= 4 ? "!" : "✓"}</span>
                <p dangerouslySetInnerHTML={{ __html: t(key, "") }} />
              </div>
            ))}
          </div>
          <p className="fine"><a href="https://github.com/immane/nxa/blob/main/SECURITY.md" dangerouslySetInnerHTML={{ __html: t("trust.policy", "Security policy →") }} /></p>
        </section>

        <section id="install" className="section" aria-labelledby="install-title">
          <header className="section-head">
            <p className="kicker">{t("install.kicker", "06 / install")}</p>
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
