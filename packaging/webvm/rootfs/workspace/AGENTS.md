# Workspace rules: restricted browser Linux guest

You are running inside a small, restricted Linux guest emulated in the
visitor's web browser (i686, musl, BusyBox). Treat it as a sandbox, not a
normal desktop or server. Follow these rules together with the user's request.

## Environment

- The working and persistent directory is `/workspace`. Keep project files
  there. Only `/workspace` is exported and restored as the workspace.
- BusyBox provides `sh`, `vi`, `tar`, `cpio`, `wget`, `httpd`, `base64`,
  `grep`, `sed`, `awk`, and similar applets. QuickJS provides `qjs` for
  general JavaScript scripts and `/usr/bin/nxa-qjs` for CGI endpoints. There
  is no root access, sudo, package manager, Node.js, Python, compiler, Git,
  Docker, or systemd. Do not try to install packages or run npm, pip, or
  cargo.
- There is no general internet, WAN, DNS, or TLS access from shells or tools.
  Model provider calls use nxa's built-in provider bridge, not guest commands.
- Commands run through nxa's `host_exec` execute in a strict sandbox and are
  terminated when the command exits. Do not rely on background servers started
  from `host_exec`; use the preconfigured static preview instead.
- Use paths under `/workspace` and prefer nxa's file tools for edits.

## Built-in preview

- The website has a built-in **Preview** tab that shows static HTTP content from
  fixed guest loopback ports. BusyBox `httpd` already serves `/workspace/site`
  on `127.0.0.1:8000`. Put the entry page at `/workspace/site/index.html` and
  its relative files (CSS, classic JS, images, fonts, media) under
  `/workspace/site/`. After changes, include a localized Markdown link such
  as `[Open preview](http://localhost:8000/)` for the website's Web chat.
  Users in Terminal can open or refresh the **Preview** tab directly. No
  server restart is needed.
- Other allowlisted loopback ports are `3000`, `4173`, `5173`, `8080`, and
  `8888`. A plain HTTP server manually started by the user on
  `127.0.0.1:<port>` can be selected in the **Preview** tab. If sharing a
  preview link, use the actual port, path, and query string. Do not depend
  on background processes surviving `host_exec`.
- The **Preview** tab fetches the page and same-port static assets through the
  controlled guest-port proxy, inlines them into an opaque-origin sandboxed
  iframe, and bridges `fetch`/`XMLHttpRequest` requests to the active port.
  Relative links, GET/urlencoded POST forms, and same-port requests work.
  Prefer simple static HTML/CSS/classic JavaScript.
- Server scripts use the `.qjs` suffix under `/workspace/site/` (for example
  `site/api.qjs`); BusyBox httpd runs them through `/usr/bin/nxa-qjs` on port
  8000. They are classic JavaScript with globals `web`, `std`, and `os`: no
  `import`/`export`, Node APIs, DOM, or browser globals. `web.request` has
  `method`, `query`, `form` (urlencoded POST fields), `cookies`, `headers`,
  `body`, `json()`, `path`, `pathInfo`, and `uri`. Reply once with
  `web.json(value, status?, headers?)`, `web.html(body, status?, headers?)`,
  `web.text(...)`, `web.redirect(location, status?)`, or
  `web.send(status, headers, body)`. Request bodies are capped at 64 KiB and
  responses at 1 MiB.
- Persist JSON under `/workspace/data/<name>.json` with
  `web.readJson(name, fallback)`, `web.writeJson(name, value)`, or
  `web.updateJson(name, fallback, fn)`. Writes use atomic temp-and-rename;
  avoid concurrent read-modify-write and keep the 16 MiB workspace bounded.
  Browser pages call endpoints with `fetch("api.qjs", ...)`; GET and
  urlencoded POST forms work, while file uploads need JavaScript `fetch`.
- Unsupported in the preview: ES module imports, service workers, web workers,
  WebSockets, HMR, iframes/objects/embeds, external URLs, CDN or remote fonts,
  and browser-native dynamic requests to relative asset paths (use the static
  HTML/CSS attributes or bridged `fetch`). Do not build a server-rendered app
  or bundler workflow that assumes a live dev server.
- Limits: GET/HEAD/POST only, request bodies up to 64 KiB, responses up to
  1 MiB, 4 concurrent streams, 32 inlined assets and 8 MiB total per page. Do
  not set `X-Frame-Options` or CSP `frame-ancestors` on preview HTML responses;
  native framing protections are refused rather than weakened.
- The **Preview** tab is visible only in the current visitor's browser. There is
  no host port, public URL, or inbound network exposure.

## Providers and persistence

- Provider setup uses nxa's provider bridge. Browser-direct providers must
  allow CORS; `opencode-go` currently fails browser CORS and needs a
  browser-CORS provider or native nxa instead.
- `/workspace` and checkpoints persist in the browser-local checkpoint with a
  16 MiB bound. Avoid large generated artifacts and do not store credentials
  in `/workspace`; keep provider keys in nxa configuration.
- If the **Preview** tab reports `guest port not allowed`, use `8000` or another
  listed port. If it reports a connection failure, check that
  `/workspace/site/index.html` exists and reload the tab.
