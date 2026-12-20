# nxa website

Next.js (App Router) + Tailwind CSS product site with a client-side WebVM
demo. The legacy static files (`index.html`, `styles.css`, `i18n.js`,
`main.js`, `demo/`) remain in this directory while the existing GitHub Pages
deployment stays available for rollback. The Next.js app is the new source of
truth for pages and translations; `scripts/check-website-i18n.py` checks both
trees while the legacy page remains.

## Preview locally

```sh
cd website
npm ci
NXA_WEBVM_V86_DIR=/path/to/v86/package \
NXA_WEBVM_FIRMWARE_DIR=/path/to/v86-firmware \
npm run dev
```

`npm run dev` and `npm run build` run `scripts/prepare-site.mjs` first. It
copies the browser VM modules (`lib/vm`, `lib/bridge`, `lib/storage`), the
marketing assets and the trusted nxa Web shell into `public/` (generated files
are gitignored). When `dist/webvm/manifest.json` exists it also copies the
kernel/rootfs/package into `public/webvm-assets/`; when the v86/firmware
environment variables point at the pinned v86 package and firmware, it copies
those into `public/webvm/{v86,firmware}` and writes
`public/webvm/config.json` from the manifest. Without those assets the site
still builds and the demo shows an explicit unavailable notice with download
links instead of failing.

On a LAN HTTP preview, browsers without Web Crypto must support Fetch integrity
to verify the package. The guest also verifies the package before installation.
Use HTTPS or localhost for persistent checkpoints, which require Web Crypto
and Web Locks.

Build and run the production preview:

```sh
cd website
NXA_WEBVM_V86_DIR=/path/to/v86/package \
NXA_WEBVM_FIRMWARE_DIR=/path/to/v86-firmware \
npm run build
npm run start -- -H 127.0.0.1 -p 3000
```

The WebVM assets are published before they are referenced. For a Vercel
preview, upload the immutable `dist/webvm` artifacts (or copy them into the
build's `public/webvm-assets/` during asset staging) and publish
`/webvm/config.json` with the pinned manifest hashes/origins. No Vercel
serverless function proxies inference or guest traffic; the browser Worker
performs direct HTTPS requests only to the admitted origins from the manifest.

## Security headers

`next.config.mjs` sets a CSP with `worker-src 'self' blob:` and
`wasm-unsafe-eval` for v86, `frame-ancestors 'self'`, `X-Frame-Options:
SAMEORIGIN` (the trusted same-origin nxa Web demo shell is framed in the Web
tab; the guest server's native `X-Frame-Options: DENY` / `frame-ancestors
'none'` headers are never weakened), `X-Content-Type-Options: nosniff`,
`Referrer-Policy`, `Permissions-Policy`, and disables `X-Powered-By`.
`/webvm-assets/*` is served immutable; `/webvm/lib/*` revalidates.

## Languages

Ten locales share `i18n/*.json`: `en`, `zh-CN`, `zh-TW`, `ja`, `ko`, `de`,
`fr`, `es`, `ru`, `pt-BR`. The Next app imports the same dictionaries for
static English SSR and client-side switching. Locale resolution follows
`?lang=`, saved `nxa.locale`, browser language, then English; switching updates
`<html lang>`, title/meta, the URL and saved preference. Alternate `hreflang`
links are emitted in `app/layout.jsx`.

```sh
python3 -B ../scripts/check-website-i18n.py
npm run test:bridge
```

Commands, terminal samples, product names and code identifiers stay in English
on purpose.

## WebVM demo views

- **Terminal**: xterm.js attached to the guest nxa TUI (hvc1).
- **Web**: the trusted nxa Web client assets copied from
  `crates/nxa-server/web/` and served under `/nxa-web/`. Its transport shim
  forwards same-origin API fetches over a dedicated `MessageChannel` to the
  parent page after a guest health check. A failed startup retries once, then
  offers **Reconnect** without resetting the VM. The guest server remains behind the worker's authenticated hvc3
  channel. The dummy browser token is replaced by the guest agent's per-boot
  authority and is never exposed to the marketing page.
- **Shell**: xterm.js attached to the guest shell PTY (hvc2).
- Controls: Save (manual checkpoint), Reset (confirm; deletes only this demo
  namespace), Fullscreen, keyboard-accessible tabs and resizable workspace.
  The first clean boot saves an initial checkpoint; later visits restore it
  directly. Checkpoints stay in browser OPFS/IndexedDB, are local and
  sensitive, and never enter telemetry. Use `checkpoint.enabled=false` in the
  runtime config for a non-persistent session.

## Recovery and rollback

- Delete `website/.next`, `website/node_modules` and generated `website/public`
  subdirectories (`assets/`, `nxa-web/`, `webvm/`, `webvm-assets/`) and rerun
  `npm ci && npm run build` to rebuild from source.
- To recover a browser demo after an interrupted save/corrupt generation, the
  P4 store keeps the previous generation; for an incompatible upgrade use the
  workspace recovery path/export from the demo. Reset removes only the
  `nxa-webvm-demo` namespace in the current origin.
- Keep the legacy `website/index.html` and GitHub Pages workflow until the
  Vercel preview passes responsive/localization/headers/demo checks and the
  cutover is coordinated. The production domain change does not migrate browser
  storage.

## Legacy static preview (rollback)

```sh
python3 -m http.server 8000 --bind 127.0.0.1 --directory website
```

Legacy content still uses `i18n/*.json` fetched relative to the site root.
