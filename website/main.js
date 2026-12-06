// nxa website: small progressive enhancements. Everything works without JS.
(() => {
  "use strict";

  const reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;

  // ── Terminal replay ──────────────────────────────────────────────
  // The static markup already shows the full session. With motion allowed,
  // replay it once: commands are typed, output lines appear in sequence.
  const term = document.getElementById("term");
  if (term && !reduceMotion) {
    const code = term.querySelector("code");
    const lines = code.innerHTML.split("\n");
    const cursor = '<span class="cursor" aria-hidden="true"></span>';
    const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

    const typeCommand = async (rendered, line) => {
      // A command line is "<prompt span> text": type only the text part.
      const match = line.match(/^(<span class="p">\$<\/span> )(.*)$/);
      if (!match) return line;
      const [, prompt, text] = match;
      for (let i = 0; i <= text.length; i += 1) {
        code.innerHTML = rendered.concat(prompt + text.slice(0, i) + cursor).join("\n");
        await sleep(38 + Math.random() * 46);
      }
      await sleep(260);
      return prompt + text;
    };

    const play = async () => {
      const rendered = [];
      code.innerHTML = cursor;
      await sleep(500);
      for (const line of lines) {
        const isCommand = line.startsWith('<span class="p">$</span>');
        rendered.push(isCommand ? await typeCommand(rendered, line) : line);
        code.innerHTML = rendered.join("\n") + "\n" + cursor;
        await sleep(isCommand ? 120 : 220);
      }
    };

    const observer = new IntersectionObserver((entries) => {
      if (entries.some((entry) => entry.isIntersecting)) {
        observer.disconnect();
        play();
      }
    }, { threshold: 0.4 });
    observer.observe(term);
  }

  // ── Tabs (WAI-ARIA tabs pattern) ─────────────────────────────────
  document.querySelectorAll("[data-tabs]").forEach((root) => {
    const tabs = Array.from(root.querySelectorAll('[role="tab"]'));
    const select = (tab, focus) => {
      tabs.forEach((other) => {
        const selected = other === tab;
        other.setAttribute("aria-selected", String(selected));
        other.tabIndex = selected ? 0 : -1;
        document.getElementById(other.getAttribute("aria-controls")).hidden = !selected;
      });
      if (focus) tab.focus();
    };
    tabs.forEach((tab, index) => {
      tab.addEventListener("click", () => select(tab, false));
      tab.addEventListener("keydown", (event) => {
        const keys = { ArrowRight: 1, ArrowLeft: -1, Home: -index, End: tabs.length - 1 - index };
        if (!(event.key in keys)) return;
        event.preventDefault();
        select(tabs[(index + keys[event.key] + tabs.length) % tabs.length], true);
      });
    });
  });

  // ── Copy buttons ─────────────────────────────────────────────────
  const label = (key, fallback) => window.NXA_I18N?.t(key, fallback) ?? fallback;
  document.querySelectorAll("[data-copy]").forEach((button) => {
    button.addEventListener("click", async () => {
      const source = document.getElementById(button.dataset.copy);
      try {
        await navigator.clipboard.writeText(source.textContent);
        button.textContent = label("ui.copied", "copied");
        button.dataset.state = "done";
      } catch {
        button.textContent = label("ui.select", "select");
      }
      setTimeout(() => {
        button.textContent = label("ui.copy", "copy");
        delete button.dataset.state;
      }, 1600);
    });
  });

  // ── Current section in the nav ───────────────────────────────────
  const links = new Map(
    Array.from(document.querySelectorAll('.nav nav a[href^="#"]')).map((a) => [a.getAttribute("href").slice(1), a])
  );
  const sections = Array.from(links.keys()).map((id) => document.getElementById(id)).filter(Boolean);
  const spy = new IntersectionObserver((entries) => {
    entries.forEach((entry) => {
      if (!entry.isIntersecting) return;
      links.forEach((a) => a.removeAttribute("aria-current"));
      links.get(entry.target.id)?.setAttribute("aria-current", "true");
    });
  }, { rootMargin: "-45% 0px -50% 0px" });
  sections.forEach((section) => spy.observe(section));

  // ── Reveal sections as they enter ────────────────────────────────
  if (!reduceMotion) {
    const targets = document.querySelectorAll(".section-head, .card, .tabs, .numbers, .arch, .item, .step");
    const reveal = new IntersectionObserver((entries) => {
      entries.forEach((entry) => {
        if (!entry.isIntersecting) return;
        entry.target.classList.add("in");
        reveal.unobserve(entry.target);
      });
    }, { rootMargin: "0px 0px -8% 0px" });
    targets.forEach((element) => {
      element.classList.add("reveal");
      reveal.observe(element);
    });
  }
})();
