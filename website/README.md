# nxa website

Static product site: plain HTML, CSS and JavaScript with no build step and no
external requests. Content follows the repository [README](../README.md) and
[measurements](../docs/measurements.md); update both when the facts change.

Preview locally:

```sh
python3 -m http.server 8000 --bind 127.0.0.1 --directory website
```

Use an HTTP server rather than opening `index.html` directly: translations are
fetched from `i18n/`, so `file://` pages stay in English.

Deployment: `.github/workflows/pages.yml` publishes this directory to GitHub
Pages on every push to `main` that changes `website/`. The repository's Pages
source must be set to **GitHub Actions**.

## Languages

English is the source text in `index.html`, so the page still renders without
JavaScript. Ten locales ship initially: `en`, `zh-CN`, `zh-TW`, `ja`, `ko`,
`de`, `fr`, `es`, `ru` and `pt-BR`.

`i18n.js` picks a locale from `?lang=`, then `localStorage`, then the browser
language, falling back to English. Switching updates `<html lang>`, the page
title, the meta description and the `?lang=` parameter, and stores the choice.
`index.html` declares `hreflang` alternates for every locale.

Commands, terminal samples, the ASCII architecture diagram, product names and
code identifiers stay in English on purpose.

The home page and CLI tab summarize the same recorded `Hello, world!` run,
produced with `nxa run` in the `v0.4.1-beta.2` build. The
[raw CLI transcript](assets/hello-world-cli.txt) keeps stdout and the redacted
stderr diagnostics; it omits configuration and machine-local details.

## Editing text

1. Add `data-i18n="section.key"` to the English element, or
   `data-i18n-attr="alt:section.key"` for a translated attribute. Keys applied
   by script (`meta.title`, `meta.description`, `nav.language`, `ui.copy`,
   `ui.copied`, `ui.select`) do not need an attribute.
2. Add the key to `i18n/en.json`, then to every other locale file. Values keep
   the same inline markup (`<b>`, `<code>`, `<a href='...'>`) as the English
   source.
3. Run the offline check:

   ```sh
   python3 -B scripts/check-website-i18n.py
   ```

The check fails on missing, unused or extra keys, empty values, unbalanced
markup, or a language selector that does not match the available files. CI
runs it with the other offline packaging tests.
