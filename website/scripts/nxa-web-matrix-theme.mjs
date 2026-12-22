// Build-time additions for the copied nxa Web shell. Keep crates/nxa-server/web
// untouched so released binaries do not change. Update these anchors and the
// test whenever upstream Web shell files change; stale anchors fail the build.

function replaceOnce(source, label, before, after) {
  const index = source.indexOf(before);
  if (index < 0) throw new Error(`nxa-web-matrix-theme: missing anchor: ${label}`);
  if (source.indexOf(before, index + before.length) >= 0) {
    throw new Error(`nxa-web-matrix-theme: duplicate anchor: ${label}`);
  }
  return source.slice(0, index) + after + source.slice(index + before.length);
}

export function patchNxaWebMatrixTheme({ appJs, appCss, indexHtml, zhCn }) {
  let nextAppJs = replaceOnce(appJs, "theme set",
    "  'graphite', 'midnight', 'forest', 'ocean', 'amethyst', 'ink', 'fjord', 'twilight', 'mocha', 'ember', 'dusk',",
    "  'graphite', 'midnight', 'forest', 'ocean', 'amethyst', 'ink', 'fjord', 'twilight', 'mocha', 'ember', 'dusk', 'matrix',");
  nextAppJs = replaceOnce(nextAppJs, "default theme fallback",
    "  const selected = themes.has(value) ? value : 'system';",
    "  const selected = themes.has(value) ? value : 'matrix';");
  nextAppJs = replaceOnce(nextAppJs, "storage-blocked default theme",
    "  applyTheme('system');",
    "  applyTheme('matrix');");
  nextAppJs = replaceOnce(nextAppJs, "explicit theme marker",
    "    localStorage.setItem('nxa.theme', input.value);",
    "    localStorage.setItem('nxa.theme', input.value);\n    localStorage.setItem('nxa.theme.explicit', '1');");

  const inkCard = '        <label class="theme-card"><input class="sr-only" type="radio" name="theme" value="ink"><span class="theme-preview" data-theme="ink" aria-hidden="true"><i></i><i></i><i></i></span><span class="theme-card-name"><span data-i18n>Ink</span> <span class="theme-check" aria-hidden="true">✓</span></span><span class="theme-card-detail" data-i18n>Dark · true black</span></label>';
  const matrixCard = '        <label class="theme-card"><input class="sr-only" type="radio" name="theme" value="matrix"><span class="theme-preview" data-theme="matrix" aria-hidden="true"><i></i><i></i><i></i></span><span class="theme-card-name"><span data-i18n>Matrix</span> <span class="theme-check" aria-hidden="true">✓</span></span><span class="theme-card-detail" data-i18n>Dark · digital rain</span></label>';
  let nextHtml = replaceOnce(indexHtml, "ink theme card", inkCard, `${inkCard}\n${matrixCard}`);

  const matrixCss = `:root[data-theme="matrix"],
.theme-preview[data-theme="matrix"] {
  color-scheme: dark;
  --bg: #010503;
  --panel: #050e08;
  --raised: #0a1a10;
  --fg: #cdf7d9;
  --muted: #74b088;
  --line: #143520;
  --line-strong: #23693d;
  --accent: #3dff7f;
  --accent-ink: #021007;
  --accent-soft: #0b2815;
  --user-bg: #0d2a17;
  --code-bg: #000301;
  --danger: #ff8f8f;
  --danger-soft: #3a1618;
  --warning: #e8f27a;
  --warning-soft: #2a2e10;
  --shadow: 0 18px 60px rgb(0 0 0 / 70%), 0 0 0 1px rgb(61 255 127 / 6%);
  --matrix-rain:
    repeating-linear-gradient(90deg, transparent 0 37px, rgb(61 255 127 / 9%) 37px 39px, transparent 39px 113px),
    repeating-linear-gradient(90deg, transparent 0 71px, rgb(61 255 127 / 6%) 71px 72px, transparent 72px 157px),
    repeating-linear-gradient(90deg, rgb(61 255 127 / 3%) 0 1px, transparent 1px 19px);
}

/* Static digital rain: faint glyph columns that fade out toward the bottom,
   under a soft green glow from the top edge. Kept static so it stays quiet
   behind text. */
:root[data-theme="matrix"] body:not([data-backdrop="image"]) {
  background:
    radial-gradient(ellipse 80% 40% at 50% -10%, rgb(61 255 127 / 10%), transparent 70%),
    linear-gradient(180deg, transparent 0, var(--bg) 82%),
    var(--matrix-rain),
    var(--bg);
}

:root[data-theme="matrix"] body:not([data-backdrop="image"]) .composer-region {
  background: transparent;
}

.theme-preview[data-theme="matrix"] {
  background:
    linear-gradient(180deg, transparent 0, var(--bg) 90%),
    var(--matrix-rain),
    var(--bg);
}

:root[data-theme="matrix"] ::selection {
  background: rgb(61 255 127 / 30%);
  color: #effff3;
}

`;
  let nextCss = replaceOnce(appCss, "fjord theme block", ':root[data-theme="fjord"],', `${matrixCss}:root[data-theme="fjord"],`);

  let nextZhCn = replaceOnce(zhCn, "Chinese theme labels",
    '  "Ink": "墨色",\n  "Dark · true black": "深色 · 纯黑",',
    '  "Ink": "墨色",\n  "Dark · true black": "深色 · 纯黑",\n  "Matrix": "矩阵",\n  "Dark · digital rain": "深色 · 数字雨",');

  if (!nextAppJs.includes("'matrix',") || !nextAppJs.includes("? value : 'matrix'")
      || !nextHtml.includes('value="matrix"') || !nextCss.includes(':root[data-theme="matrix"]')) {
    throw new Error("nxa-web-matrix-theme: incomplete patch");
  }
  return { appJs: nextAppJs, appCss: nextCss, indexHtml: nextHtml, zhCn: nextZhCn };
}
