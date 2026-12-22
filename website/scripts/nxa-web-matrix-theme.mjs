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

  const inkCard = '        <label class="theme-card"><input class="sr-only" type="radio" name="theme" value="ink"><span class="theme-preview" data-theme="ink" aria-hidden="true"><i></i><i></i><i></i></span><span class="theme-card-name"><span data-i18n>Ink</span> <span class="theme-check" aria-hidden="true">✓</span></span><span class="theme-card-detail" data-i18n>Dark · true black</span></label>';
  const matrixCard = '        <label class="theme-card"><input class="sr-only" type="radio" name="theme" value="matrix"><span class="theme-preview" data-theme="matrix" aria-hidden="true"><i></i><i></i><i></i></span><span class="theme-card-name"><span data-i18n>Matrix</span> <span class="theme-check" aria-hidden="true">✓</span></span><span class="theme-card-detail" data-i18n>Dark · digital rain</span></label>';
  let nextHtml = replaceOnce(indexHtml, "ink theme card", inkCard, `${inkCard}\n${matrixCard}`);

  const matrixCss = `:root[data-theme="matrix"],
.theme-preview[data-theme="matrix"] {
  color-scheme: dark;
  --bg: #020604;
  --panel: #06110a;
  --raised: #0a1c10;
  --fg: #d8ffe4;
  --muted: #78b98d;
  --line: #173d24;
  --line-strong: #2f7d4b;
  --accent: #39ff88;
  --accent-ink: #031008;
  --accent-soft: #0c2d18;
  --user-bg: #10331d;
  --code-bg: #010402;
  --danger: #ff8d8d;
  --danger-soft: #3a1618;
  --warning: #ffe07a;
  --warning-soft: #332c12;
  --shadow: 0 18px 60px rgb(0 0 0 / 65%);
}

:root[data-theme="matrix"] body:not([data-backdrop="image"]) {
  background:
    repeating-linear-gradient(180deg, rgb(57 255 136 / 4%) 0 1px, transparent 1px 24px),
    radial-gradient(circle at 82% 0%, rgb(57 255 136 / 12%), transparent 42%),
    var(--bg);
}

`;
  let nextCss = replaceOnce(appCss, "fjord theme block", ':root[data-theme="fjord"],', `${matrixCss}:root[data-theme="fjord"],`);

  let nextZhCn = replaceOnce(zhCn, "Chinese theme labels",
    '  "Ink": "墨色",\n  "Dark · true black": "深色 · 纯黑",',
    '  "Ink": "墨色",\n  "Dark · true black": "深色 · 纯黑",\n  "Matrix": "矩阵",\n  "Dark · digital rain": "深色 · 数字雨",');

  if (!nextAppJs.includes("'matrix',") || !nextHtml.includes('value="matrix"')
      || !nextCss.includes(':root[data-theme="matrix"]')) {
    throw new Error("nxa-web-matrix-theme: incomplete patch");
  }
  return { appJs: nextAppJs, appCss: nextCss, indexHtml: nextHtml, zhCn: nextZhCn };
}
