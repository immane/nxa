# nxa website

The product website and in-browser WebVM demo for
[nxa](https://github.com/immane/nxa).

Built with Next.js (App Router), React, Tailwind CSS, xterm.js and v86, the
site combines a static product landing page with a client-side 32-bit Linux
guest that runs the real nxa TUI, shell and Web client entirely in the browser.
No server executes user tasks or proxies model traffic for the demo.

## Highlights

- Retro terminal landing page with an animated terminal GIF (excerpted from
  `../docs/images/demo.gif`), Web and desktop screenshots, a live demo, and
  copyable example prompts and install commands.
- Live WebVM workspace with Terminal, Web, Preview, Files and Shell views, Save,
  Reset, Fullscreen and a resizable panel.
- Trusted same-origin nxa Web client connected to the guest server through a
  dedicated `MessageChannel` bridge.
- Browser-local checkpoints in OPFS/IndexedDB with automatic initial save,
  reload restore and TUI repaint after restore.
- Ten complete locales with URL, storage and browser-language resolution.
- The footer theme picker defaults to Auto, selecting Christmas from December 20
  through January 7 (local time). Manual choices persist in local storage. Christmas
  adds snowfall, snow on panel edges and a pixel Santa hat on the Playground.
  Reduced motion keeps the decorations static.
- Strict CSP, frame and content-type headers; no external script or proxy
  dependency for page delivery.

## Tech stack

| Layer | Technology |
| --- | --- |
| Framework | Next.js 16 App Router, React 19, Tailwind CSS 4 |
| Terminal | xterm.js 6 with Fit addon |
| Virtual machine | v86 (WASM), Linux i686 guest, virtio-console channels |
| Web client | Trusted shell from `crates/nxa-server/web` served under `/nxa-web/` |
| Storage | Origin Private File System (OPFS) + IndexedDB |
| Language | JavaScript/JSX, CSS, Node.js ESM scripts |

## Quick start

### Requirements

- Node.js 22+ and npm.
- Python 3 for `npm run check:i18n`.
- The repository checkout includes `vendor/webvm/` and the trusted shell
  source in `../crates/nxa-server/web`.

### Install and run

```sh
npm ci
npm run dev
```

Open http://localhost:3000. The WebVM demo needs either a published
`nxa-i686-linux-musl` release asset or a local WebVM build.

`npm run dev` and `npm run build` run `scripts/prepare-site.mjs` first. It
copies the browser modules (`lib/vm`, `lib/bridge`, `lib/storage`), marketing
assets and the trusted nxa Web shell into `public/` (generated files are
gitignored). It stages the bundled guest in `public/webvm-assets/`, copies
v86 and firmware into `public/webvm/{v86,firmware}` and generates
`public/webvm/config.json`. A local `../dist/webvm/manifest.json` takes
precedence for the guest. `NXA_WEBVM_V86_DIR` and `NXA_WEBVM_FIRMWARE_DIR`
optionally override the bundled emulator and firmware.
The landing page reads the macOS arm64 DMG size and tag from GitHub Latest
at build time and revalidates on demand after an hour. If Latest lacks the
DMG, it checks recent published releases, including betas. If metadata is
unavailable, the card links to GitHub Releases without a size or version.

For release discovery, CI sets `NXA_WEBVM_GITHUB_TOKEN` to the job's
read-only token. Only GitHub API metadata requests use it; public asset
downloads remain anonymous and are checked against the release digest.

`scripts/prepare-site.mjs` also patches the copied
`public/nxa-web/assets/app.js` with `scripts/nxa-web-confirm-patch.mjs` so
embedded nxa Web confirmations call the host `nxaConfirm` modal hook while
the upstream `crates/nxa-server/web/app.js` and released binaries stay
unchanged. The website shell leaves first-run Provider setup manual so opening
an installed website app does not interrupt with Settings. This is a
source-anchor patch: whenever
`crates/nxa-server/web/app.js` changes, update the anchors in
`scripts/nxa-web-confirm-patch.mjs` and its test. `npm run build` fails if an
anchor is missing or duplicated.
The copied shell links to a stylesheet named with a digest of its contents,
so browser and CDN caches cannot reuse an older stylesheet after it changes.

On a LAN HTTP preview, browsers without Web Crypto must support Fetch integrity
to verify the install package; the guest installer independently verifies the
package before installation. Use HTTPS or localhost for persistent checkpoints,
which require Web Crypto and Web Locks.

### Production preview

```sh
npm run build
npm run start -- -H 127.0.0.1 -p 3000
```

## Scripts

| Command | Purpose |
| --- | --- |
| `npm run prepare:site` | Stage generated assets into `public/`. |
| `npm run dev` | Prepare assets and start the Next.js dev server with webpack. |
| `npm run build` | Prepare assets and create the production build. |
| `npm run start` | Serve the production build. |
| `npm run test:bridge` | Run the provider bridge Node tests. |
| `npm run test:vm` | Run the VM preview Node tests. |
| `npm run check:i18n` | Validate locale keys and markup coverage. |

## Project structure

```text
website/
├── app/                    # App Router layout, page and global styles
├── components/             # LandingPage, WebVmWorkspace, I18n provider
├── i18n/                   # Ten locale dictionaries (en, zh-CN, zh-TW, ja, ko, de, fr, es, ru, pt-BR)
├── lib/
│   ├── vm/                 # WebVM Worker, guest channels, installer protocol, provider host
│   ├── bridge/             # Direct provider bridge and protocol validation
│   └── storage/            # OPFS/IndexedDB checkpoint store
├── assets/                 # Source marketing assets copied to public/assets
├── scripts/                # Asset staging and trusted nxa-web transport shim
├── public/                 # Generated runtime assets (gitignored)
├── next.config.mjs         # CSP and security headers
└── package.json            # Project scripts and dependencies
```

## Architecture

```mermaid
flowchart TB
  subgraph Browser["Browser — same origin"]
    direction TB
    UI["Next.js static UI<br/>LandingPage · WebVmWorkspace · I18n"]
    XTerm["xterm.js<br/>Terminal + Shell views"]
    Frame["Trusted nxa Web shell<br/>/nxa-web/ iframe"]
    Worker["WebVM Worker<br/>v86 emulator · channel RPC"]
    Bridge["Direct provider bridge<br/>allowlisted HTTPS origins"]
    Store[("OPFS + IndexedDB<br/>checkpoint generations")]
  end

  subgraph Guest["32-bit Linux guest — runs locally in v86"]
    Agent["nxa-webvm-agent"]
    TUI["nxa TUI<br/>PTY hvc1"]
    GuestShell["Guest shell<br/>PTY hvc2"]
    Server["nxa server<br/>HTTP hvc3"]
    ProviderRelay["Provider relay<br/>hvc0"]
  end

  subgraph Hosting["Static hosting / Vercel"]
    Static["HTML · JS · CSS · locale JSON<br/>kernel · initrd · install package · v86"]
  end

  Providers["Admitted model providers"]
  Parent["Parent page bridge<br/>health check · MessageChannel · retry"]

  Static -->|"HTTPS delivery"| UI
  UI --> XTerm
  UI --> Parent
  Parent -->|"mounts iframe"| Frame
  Frame <-->|"API fetch over MessageChannel"| Parent
  Parent <-->|"Worker RPC"| Worker
  XTerm <-->|"PTY attach / input / output"| Worker
  Worker <-->|"save / restore"| Store
  Worker <-->|"virtio-console hvc0–hvc3"| Agent
  Agent --> TUI
  Agent --> GuestShell
  Agent --> Server
  Server <-->|"HTTP requests and responses"| Worker
  Server <-->|"provider RPC"| ProviderRelay
  ProviderRelay <-->|"hvc0 frames"| Worker
  Worker --> Bridge
  Bridge -->|"direct HTTPS / SSE"| Providers
```

### Runtime boundaries

- **Static UI**: `/` is statically prerendered; locale switching happens in the
  browser from `i18n/*.json` dictionaries.
- **WebVM Worker**: runs v86 off the main thread and validates every guest-port
  request (method, path, headers, port allowlist and size) before using the
  authenticated hvc3 channel.
- **Guest agent**: spawns the independent Playground's nxa TUI, shell and
  server (started with `--tools real --tools-root /workspace`), injects
  per-boot authority, and exposes the provider relay on hvc0. The WebVM guest
  is built and distributed separately from native macOS, Windows and Linux
  production packages.
- **Provider bridge**: browser direct HTTPS/SSE requests are limited to origins
  admitted by the manifest; no server-side inference proxy exists. The bridge
  allows 60 seconds for response headers and 60 seconds between nonempty
  response chunks, with a ten-minute total deadline per request.
- **Checkpoints**: saved state and workspace blobs stay in the current origin's
  OPFS/IndexedDB namespace and are never uploaded.

## WebVM workspace

- **Terminal**: xterm.js attached to the guest nxa TUI (hvc1). After restoring
  a checkpoint, the panel restores the alternate screen and SGR mouse reporting
  before displaying the resize repaint requested by the Worker.
- **Web** (default): trusted nxa Web assets copied from `crates/nxa-server/web/`
  and served under `/nxa-web/`. The iframe requests the built-in **Matrix**
  (black and green digital rain) theme via `defaultTheme=matrix` when no valid
  theme preference is saved. Standalone Web defaults to **System**.
  The parent page checks guest
  `/health`, mounts the iframe on first use and owns a dedicated
  `MessageChannel` bridge. A failed startup retries once, then shows the
  failing stage (`VM /health`, `Web bridge`, `Web client`) with **Reconnect**
  without resetting the VM. The guest server remains behind the Worker's
  authenticated hvc3 channel. Same-origin link, form and scripted navigations
  back to the outer site are blocked inside the iframe so the demo cannot nest
  the site inside itself.
- **Shell**: xterm.js attached to the guest shell PTY (hvc2), with a localized
  ASCII-art project intro on its first screen.
- **Preview**: built-in HTTP preview of fixed allowlisted guest loopback ports
  (`3000`, `4173`, `5173`, `8000`, `8080`, `8888`; default `8000`). The image's
  BusyBox `httpd` serves `/workspace/site` on port 8000, so writing
  `/workspace/site/index.html` and reloading the tab previews it without
  starting a server. `.qjs` endpoints under `/workspace/site` are run by
  `/usr/bin/nxa-qjs` through BusyBox CGI in a Bubblewrap sandbox (read-only
  system files, writable `/workspace`, no network, 15-second CGI timeout).
  QuickJS exposes globals `web`, `std`, and `os`; `web.request` parses CGI
  method/query/cookies/headers/body and `web.send`/`web.json`/`web.html`/
  `web.text`/`web.redirect` write the response. JSON state is stored under
  `/workspace/data` (`web.readJson`/`web.writeJson`/`web.updateJson`, atomic
  temp-and-rename) and uses the same workspace export/checkpoint path.
  The package is served from a Brotli-11 precompressed copy under
  `/webvm-assets/br/` with `Content-Encoding: br`; the Worker falls back to
  the raw `/webvm-assets/` URL if a browser cannot decode Brotli or the
  compressed response fails verification.
  On fresh boots only, before workspace recovery, the
  website moves the known stock welcome file to `/tmp/nxa-welcome.html`
  so the first edit can create the entry file. The **Preview** tab shows a welcome
  page for a missing `/` on port 8000. Restored snapshots keep their files.
  The parent fetches the entry HTML and same-port CSS,
  classic scripts, images, fonts and media through the VM client, inlines them
  into a self-contained document, and mounts it only inside an opaque-origin
  sandboxed iframe (`sandbox="allow-scripts allow-forms"` plus a restrictive
  inline CSP; native form navigation stays blocked by `form-action 'none'` and
  the runtime intercepts submissions).
  Each preview document has separate in-memory `localStorage` and
  `sessionStorage` substitutes (4096 entries and 524288 UTF-16 code units
  per store). Reloading clears them. The first script loading error, uncaught
  script error, or unhandled rejection appears inside the preview; click it
  to dismiss.
  Relative links, GET/urlencoded POST forms and `fetch`/`XMLHttpRequest` calls
  to the active port are bridged over a token-checked `postMessage` channel;
  external URLs,
  ES module imports, workers, frames, WebSockets and host-origin requests are
  not available. Relative document URLs resolve against a synthetic invalid
  base instead of the outer site, and a frame that navigates away from the
  preview runtime is replaced with a blocked-navigation notice. Requests to `.qjs` endpoints use classic JavaScript only:
  `import`/`export`, Node APIs (`require`, `fs`, `process`), DOM globals, and
  background servers are unavailable. `web.request.form` parses urlencoded
  POST form bodies. File fields in forms and `FormData` are rejected; send a
  file directly as the `fetch` body instead.
  Request bodies are capped at 64 KiB and
  responses at 1 MiB. Responses carrying `X-Frame-Options` or CSP
  `frame-ancestors` are refused rather than weakened. Per-page limits are 32
  fetched assets / 8 MiB downloaded, 128 inline references / 12 MiB cumulative
  inline bytes and a 16 MiB transformed document alongside the proxy's 64 KiB
  request, 1 MiB response and 4 concurrent-stream limits. Cyclic CSS imports
  are skipped. The preview queue holds up to 48 requests, and time spent
  waiting in that queue counts toward each request's timeout.
  To generate an interactive page, click a suggested prompt on the App welcome
  screen to fill the composer, then edit it or send it. Once nxa writes
  `/workspace/site/index.html`, click **Open preview** in the Web reply or
  open the **Preview** tab directly. HTTP links to `localhost` or `127.0.0.1`
  on an allowlisted guest port in assistant replies open the guest preview
  at that port, including the URL's path and query string. The examples
  are short prompts, not bundled pages; API details live in the guest
  instructions rather than the prompt text.

  The sandbox exposes `window.nxa` to classic scripts. The generated page
  owns its UI, game rules, audio analysis and visual code. See the
  [guest instructions](demo/workspace-instructions.md#effects-outside-the-preview)
  for a working signal example.
  - `nxa.background.set({css, js})` creates a full-viewport background;
    `nxa.effects.set({css, js})` creates a translucent screen-blended overlay.
    Each replaces that layer. Supply a CSS string, a classic JS string or
    standalone arrow function, or both CSS and JS (65536 UTF-16 units total).
    Mount requests within 250 ms of the previous mount are ignored per layer.
  - Each layer runs in a separate inert `allow-scripts` sandbox with the
    preview CSP and no preview or host globals. Functions run from source
    without closures. Neither layer receives the preview token or access to
    the host DOM.
  - Use `.emit(number)` on either layer to dispatch a `signal` event on its
    window with a finite numeric `detail` (latest value per ~33 ms, including
    during load). Use `.clear()` to remove just that layer.
  - `nxa.theme.set({accent, haze, edge})` takes three `#RRGGBB` strings;
    the last palette request in each 250 ms window wins.
  - `nxa.site.set({theme, layout, text})` validates and replaces the host page
    edit: colors, section order and width, optional copy, and workspace
    captions. `nxa.site.clear()` restores defaults without stopping effects.
  - A preview palette, a nonempty site theme, or either visual layer suspends
    the footer theme until the last visual override clears. Text and layout
    edits alone keep the selected theme. Preview changes never overwrite the
    visitor's saved preference.
  - `nxa.site.onLayout(callback)` subscribes to viewport-relative bounds for
    named host regions. Generated layers receive the same snapshot in a
    `layout` event and can follow the workspace frame as the page moves.
    Foreground layers can opt into ordinary blending with `blend: "normal"`.
  - `nxa.reset()` clears all visuals. Reloading also clears them; switching
    views keeps them active. The reset button pauses effects until the next
    preview load. Reduced motion disables both generated layers.

  Listen for a `message` from `window.parent` with
  `event.data?.type === "nxa-preview-hidden"` to pause game loops and audio
  when the visitor pauses effects. The parent checks the sending frame and
  token and validates layer payloads and theme colors.
- **Files**: browses the uncompressed workspace tar from `exportWorkspace()`
  in a client-side tree. UTF-8 text files are editable (up to 512 KiB) in a
  CodeMirror 6 editor with lazy language highlighting from
  `@codemirror/language-data` (mainstream web, systems, scripting, config and
  markup languages), plus Save/Revert, `Ctrl/Cmd+S`, unsaved-change
  confirmation, and New file/New folder actions; saves build a tar overlay and
  call `importWorkspace()`. Markdown files can switch between editing and a
  sanitized rendered preview (`markdown-it` with raw HTML disabled). Images,
  audio and video preview read-only via object URLs, while unknown binary
  files show metadata and remain downloadable. The whole workspace
  can be downloaded, and drag-and-drop (files or folders) or the Import
  button imports into `/workspace` with overwrite confirmation and a 16 MiB
  limit. Leaving the Files tab with unsaved edits prompts first; confirming
  discards the draft and restores the saved file, while canceling stays in
  Files. Entering the Files tab reloads the workspace automatically, and
  imports and saves notify the Preview tab to reload automatically.
  Workspace actions stay at the top of the file tree. The editor toolbar
  holds file actions and the sidebar toggle, which stays visible when the
  tree is collapsed. On desktop, drag the divider or use arrow keys to resize
  the sidebar; double-click to reset. On narrow screens, Files opens with a
  full-width tree. Tap a file
  to edit or preview it, and use the sidebar button to return to the tree
  without discarding the current draft. An amber dot marks unsaved edits.
  It works without a writable checkpoint lock, though changes still need a
  writable tab to be checkpointed; deletion, renaming, moving and paths
  outside `/workspace` remain unsupported until the guest FS protocol lands.
  Current snapshot limits: every save re-exports the whole workspace, saves do
  not detect concurrent guest/agent writes, text saves default to mode `0644`
  instead of preserving executable bits, late refreshes can replace a newer
  draft, and file saves are independent of the top-level checkpoint Save.
  The snapshot-hardening and guest FS protocol follow-up is described in
  [`docs/design/19-browser-linux-demo.md`](../docs/design/19-browser-linux-demo.md#workspace-files-panel).
- **Guest instructions**: edit [`demo/workspace-instructions.md`](demo/workspace-instructions.md)
  (up to 8 KiB UTF-8) and rebuild the website. `prepare:site` includes the
  text in `/webvm/config.json`. On a fresh boot the worker appends a single
  `/workspace/AGENTS.md` entry to the initramfs in memory, before the TUI
  or server starts. The published image stays byte-for-byte identical and
  provides fallback rules for clients without this setting. A restored
  checkpoint retains its own instructions, including user edits; reloading
  a saved demo does not install new defaults.
- **Input containment**: Page zoom is disabled (non-scalable viewport,
  `touch-action`, and blocked pinch, Ctrl/Cmd+wheel and zoom-key gestures,
  including inside the Web iframe). Wheel input inside `.vm-tab-panels` scrolls
  only the active view's inner content and never chains to the page scrollbar at
  its scroll edges or over non-scrollable areas.
- **Controls**: Save (manual checkpoint), Reset (type `RESET CHECKPOINT` exactly
  in the red dialog to delete only this demo namespace), Fullscreen,
  keyboard-accessible tabs and a resizable workspace.
  Touch devices use in-page fullscreen so opening the keyboard does not end
  fullscreen. This also serves as the fallback when native fullscreen is
  unavailable or denied. Browser controls may remain visible.
  The first clean boot saves an initial checkpoint; later visits restore it
  directly. Set `checkpoint.enabled=false` in the runtime config for a
  non-persistent session.

## Internationalization

Ten locales share `i18n/*.json`: `en`, `zh-CN`, `zh-TW`, `ja`, `ko`, `de`, `fr`,
`es`, `ru`, `pt-BR`. The app imports the same dictionaries for static English
SSR and client-side switching. Locale resolution follows `?lang=`, saved
`nxa.locale`, browser language, then English; switching updates `<html lang>`,
title/meta, the URL and the saved preference. Alternate `hreflang` links are
emitted in `app/layout.jsx`.

Commands, terminal samples, product names and code identifiers stay in English
on purpose.

## Security headers

`next.config.mjs` sets a CSP with `worker-src 'self' blob:` and
`wasm-unsafe-eval` for v86, plus `unsafe-eval` only during Next.js development
so webpack's development runtime and fast refresh can evaluate module code;
production builds omit `unsafe-eval`. `frame-ancestors 'self' https://lam.wiki
https://www.lam.wiki` (the trusted same-origin nxa Web demo shell is framed in
the Web tab, and `https://lam.wiki` / `https://www.lam.wiki` may embed the
site; all other origins are blocked. No `X-Frame-Options` header is sent. The
guest server's native `X-Frame-Options: DENY` / `frame-ancestors 'none'`
headers are never weakened),
`X-Content-Type-Options: nosniff`, `Referrer-Policy`, `Permissions-Policy`, and
disables `X-Powered-By`.
Guest HTML from the **Preview** tab is never served from the website origin or
executed in the host document: it is transformed into a self-contained
sandboxed `srcdoc` document with its own restrictive CSP and communicates only
through the controlled VM client. `/webvm-assets/*` is served immutable;
`/webvm-assets/br/*` adds `Content-Encoding: br` and an octet-stream content
type for precompressed packages; `/webvm/lib/*` revalidates.

## Deployment

Run `npm run build` from `website/` with access to `../crates/nxa-server/web`.
The build fetches `nxa-i686-linux-musl` from `immane/nxa` on GitHub, preferring
Latest and otherwise checking recent releases (including prereleases).
It verifies the size and SHA-256 against GitHub's release metadata and serves
the package from a content-specific URL. Before the first package is published
the site builds with the demo unavailable. Download or integrity errors fail
the build. A local `../dist/webvm/manifest.json` bypasses the download.

- Set the optional GitHub Actions secret `VERCEL_DEPLOY_HOOK_URL` to the
  website's production deploy hook to request a rebuild after each release.
  Otherwise redeploy manually after publishing.
- To refresh the guest, copy `manifest.json`, `nxa-webvm-bzImage` and
  `nxa-webvm-rootfs.cpio.gz` from the same `dist/webvm/` build into
  `website/vendor/webvm/`. Omit `nxaVersion`, `package.bytes` and
  `package.sha256` from the template; the website fills these at build time.
- Keep the site and `/nxa-web/` on the same origin so the iframe bridge and
  CSP remain valid.
- No serverless function proxies inference or guest traffic; provider requests
  are direct HTTPS calls from the browser Worker to manifest-approved origins.

## Recovery

- Delete `.next/`, `node_modules/` and generated `public/` subdirectories
  (`assets/`, `nxa-web/`, `webvm/`, `webvm-assets/`) and rerun
  `npm ci && npm run build` to rebuild from source.
- For a corrupted or interrupted checkpoint, the store keeps the previous
  generation; **Reset** clears only the `nxa-webvm-demo` namespace in the
  current origin.
- A different origin (for example a new preview domain) starts with fresh
  browser storage.

## License

Part of nxa and released under the [MIT License](../LICENSE).
