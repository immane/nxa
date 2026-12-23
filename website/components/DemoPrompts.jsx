import { useState } from "react";

const promptPools = [
  [
    "demo.homepage", "demo.clock", "demo.pomodoro", "demo.calculator", "demo.todo",
    "demo.password", "demo.markdown", "demo.converter", "demo.palette",
  ],
  [
    "demo.merge", "demo.memory", "demo.pixelArt", "demo.typing", "demo.piano", "demo.reaction",
  ],
  [
    "demo.stars", "demo.particles", "demo.orbits", "demo.monitor", "demo.city", "demo.blackHole",
  ],
  [
    "demo.cyberpunk", "demo.aurora", "demo.sunset", "demo.vaporwave", "demo.forest", "demo.ocean",
    "demo.snake", "demo.player", "demo.rain", "demo.victory",
  ],
];

function pickPrompts({ prompts: previous = [], seen = new Set() } = {}) {
  const used = new Set(seen);
  const prompts = promptPools.map((pool) => {
    if (pool.every((key) => used.has(key))) {
      for (const key of pool) used.delete(key);
    }
    const available = pool.filter((key) => !used.has(key) && !previous.includes(key));
    const pick = available[Math.floor(Math.random() * available.length)];
    used.add(pick);
    return pick;
  });
  return { prompts, seen: used };
}

export default function DemoPrompts({ t, composer }) {
  const [{ prompts }, setSelection] = useState(pickPrompts);

  function fillComposer(text) {
    if (composer.disabled) return;
    composer.value = text;
    composer.focus();
    composer.setSelectionRange(text.length, text.length);
    const { Event } = composer.ownerDocument.defaultView;
    composer.dispatchEvent(new Event("input", { bubbles: true }));
  }

  return (
    <section className="demo-prompts" aria-labelledby="demo-prompts-title">
      <h2 className="demo-prompts-hint" id="demo-prompts-title">
        <span className="demo-prompts-token" aria-hidden="true">$</span>
        <span>: {t("demo.examples")}</span>
      </h2>
      <button className="demo-prompts-random" type="button" onClick={() => setSelection(pickPrompts)}>
        <span className="demo-prompts-token" aria-hidden="true">$</span>
        <span className="demo-prompts-token" aria-hidden="true">random</span>
        <span><span aria-hidden="true">;: </span>{t("demo.shuffle")}</span>
      </button>
      <div className="demo-prompts-grid" aria-live="polite" aria-atomic="true">
        {prompts.map((key) => (
          <button key={key} type="button" aria-controls="message" onClick={() => fillComposer(t(key))}>
            {t(key)}
          </button>
        ))}
      </div>
    </section>
  );
}
